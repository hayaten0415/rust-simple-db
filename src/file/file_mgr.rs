use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use super::{BlockId, Page};

/// 読み書きは常にブロック境界から、ちょうど1ブロック分だけ行う。
///
/// # 永続化の契約
///
/// `write` と `append` は、データをストレージへ同期してから戻る。本書がファイルを "rws" で
/// 開くのに対応する。上位層のリカバリは「戻った書き込みはディスク上にある」ことを前提にする。
///
/// # 並行性
///
/// すべての操作を1つのロックで直列化する。本書の `synchronized` に対応する。
pub struct FileMgr {
    db_directory: PathBuf,
    blocksize: usize,
    is_new: bool,
    open_files: Mutex<HashMap<String, File>>,
    /// あと何回の書き込みを成功させるか。`None` なら制限しない。
    writes_left: Mutex<Option<usize>>,
}

impl FileMgr {
    /// 名前が "temp" で始まるファイルは、前回の実行が残した一時テーブルとみなして削除する。
    pub fn new(db_directory: impl AsRef<Path>, blocksize: usize) -> io::Result<Self> {
        assert!(blocksize > 0, "block size must be positive");
        let db_directory = db_directory.as_ref().to_path_buf();
        let is_new = !db_directory.exists();
        if is_new {
            fs::create_dir_all(&db_directory)?;
        }
        for entry in fs::read_dir(&db_directory)? {
            let entry = entry?;
            if entry.file_name().to_string_lossy().starts_with("temp") {
                fs::remove_file(entry.path())?;
            }
        }
        Ok(Self {
            db_directory,
            blocksize,
            is_new,
            open_files: Mutex::new(HashMap::new()),
            writes_left: Mutex::new(None),
        })
    }

    /// ファイルの末尾より先を読んだ場合、足りない部分はゼロで埋める。本書のコードは読めた
    /// バイト数を確認しないので、ページに以前の内容が残る。それは意図した挙動ではないため、
    /// 「まだ書かれていないブロックはゼロに見える」と定義した。
    pub fn read(&self, blk: &BlockId, p: &mut Page) -> io::Result<()> {
        self.check_page_size(p);
        let offset = self.offset_of(blk)?;
        let mut files = self.lock_files();
        let f = self.get_file(&mut files, blk.file_name())?;
        f.seek(SeekFrom::Start(offset))?;
        let buf = p.contents_mut();
        let mut filled = 0;
        while filled < buf.len() {
            match f.read(&mut buf[filled..]) {
                Ok(0) => break, // end of file
                Ok(n) => filled += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        buf[filled..].fill(0);
        Ok(())
    }

    /// ファイルの末尾より先のブロックに書くと、ファイルはそこまで伸びる。
    /// クラッシュの検証用。あと `successful_writes` 回の書き込み(`write` と `append`)を成功させ、
    /// それ以降はすべて失敗させる。失敗した書き込みはディスクを変更しない。
    ///
    /// 書き込みの「間」で止まった状態を作る。1回の書き込みが途中で切れる場合は模さない。
    pub fn fail_after_writes(&self, successful_writes: usize) {
        *self.lock_writes_left() = Some(successful_writes);
    }

    pub fn write(&self, blk: &BlockId, p: &Page) -> io::Result<()> {
        self.check_page_size(p);
        let offset = self.offset_of(blk)?;
        let mut files = self.lock_files();
        self.use_one_write()?;
        let f = self.get_file(&mut files, blk.file_name())?;
        f.seek(SeekFrom::Start(offset))?;
        f.write_all(p.contents())?;
        f.sync_data()
    }

    pub fn append(&self, filename: &str) -> io::Result<BlockId> {
        let mut files = self.lock_files();
        self.use_one_write()?;
        let f = self.get_file(&mut files, filename)?;
        let newblknum = self.blocks_in(f)?;
        let blk = BlockId::new(filename, newblknum);
        f.seek(SeekFrom::Start(self.offset_of(&blk)?))?;
        f.write_all(&vec![0; self.blocksize])?;
        f.sync_data()?;
        Ok(blk)
    }

    /// ファイルに含まれるブロックの数。ファイルが無ければ空のファイルを作り、0を返す。
    pub fn length(&self, filename: &str) -> io::Result<i32> {
        let mut files = self.lock_files();
        let f = self.get_file(&mut files, filename)?;
        self.blocks_in(f)
    }

    pub fn is_new(&self) -> bool {
        self.is_new
    }

    pub fn block_size(&self) -> usize {
        self.blocksize
    }

    fn use_one_write(&self) -> io::Result<()> {
        match &mut *self.lock_writes_left() {
            None => Ok(()),
            Some(0) => Err(io::Error::other("injected write failure")),
            Some(left) => {
                *left -= 1;
                Ok(())
            }
        }
    }

    fn lock_writes_left(&self) -> MutexGuard<'_, Option<usize>> {
        self.writes_left
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn lock_files(&self) -> MutexGuard<'_, HashMap<String, File>> {
        // ロックを持ったままpanicしたスレッドがあっても、表そのものは壊れない。
        self.open_files
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn get_file<'a>(
        &self,
        files: &'a mut HashMap<String, File>,
        filename: &str,
    ) -> io::Result<&'a mut File> {
        if !files.contains_key(filename) {
            check_plain_name(filename)?;
            let f = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(self.db_directory.join(filename))?;
            files.insert(filename.to_string(), f);
        }
        Ok(files.get_mut(filename).expect("file was just inserted"))
    }

    fn blocks_in(&self, f: &File) -> io::Result<i32> {
        let blocks = f.metadata()?.len() / self.blocksize as u64;
        i32::try_from(blocks)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "file has too many blocks"))
    }

    fn offset_of(&self, blk: &BlockId) -> io::Result<u64> {
        let blknum = u64::try_from(blk.number()).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("negative block number: {blk}"),
            )
        })?;
        Ok(blknum * self.blocksize as u64)
    }

    fn check_page_size(&self, p: &Page) {
        assert_eq!(
            p.len(),
            self.blocksize,
            "page size must equal the block size"
        );
    }
}

/// `join` は、渡された名前が `..` や `/` を含んでいても、そのままつなぐ。
/// 名前を決めるのは上の層だが、ディレクトリの外に出ないことは、ここで守る。
fn check_plain_name(filename: &str) -> io::Result<()> {
    let mut components = Path::new(filename).components();
    let plain = matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(name)), None) if name == filename
    );
    if plain {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{filename:?} is not a plain file name"),
        ))
    }
}
