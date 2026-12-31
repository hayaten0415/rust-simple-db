/// ブロック1個分の内容を保持するメモリ領域(本書 Fig. 3.14)。
///
/// 任意のオフセットに整数・バイト列・文字列を読み書きできる。どのオフセットに何を置いたかを
/// 覚えておくのは呼び出し側の責任で、`Page` 自身は中身の構造を知らない。
///
/// 範囲外のオフセットを渡すとpanicする。本書の `ByteBuffer` が実行時例外を投げるのと同じ扱い。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    bytes: Box<[u8]>,
}

/// 整数1個のバイト数。バイト列・文字列の長さプレフィックスにも使う。
const INT_BYTES: usize = size_of::<i32>();

impl Page {
    /// ゼロで埋めた `blocksize` バイトのページを作る。
    pub fn new(blocksize: usize) -> Self {
        Self {
            bytes: vec![0; blocksize].into_boxed_slice(),
        }
    }

    /// 既存のバイト列を包んだページを作る。ログレコードの組み立てと解読に使う。
    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        Self {
            bytes: bytes.into_boxed_slice(),
        }
    }

    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    /// 整数はビッグエンディアンで格納する(Javaの `ByteBuffer` の既定と同じ)。
    pub fn get_int(&self, offset: usize) -> i32 {
        let raw: [u8; INT_BYTES] = self.bytes[offset..offset + INT_BYTES]
            .try_into()
            .expect("slice has exactly INT_BYTES bytes");
        i32::from_be_bytes(raw)
    }

    pub fn set_int(&mut self, offset: usize, val: i32) {
        self.bytes[offset..offset + INT_BYTES].copy_from_slice(&val.to_be_bytes());
    }

    /// バイト列は「長さ(整数)+本体」の形で格納されている。本体への参照を返す。
    pub fn get_bytes(&self, offset: usize) -> &[u8] {
        let len = usize::try_from(self.get_int(offset)).expect("length prefix is negative");
        let start = offset + INT_BYTES;
        &self.bytes[start..start + len]
    }

    pub fn set_bytes(&mut self, offset: usize, val: &[u8]) {
        let len = i32::try_from(val.len()).expect("byte string is too long for a page");
        let start = offset + INT_BYTES;
        // 先に本体の範囲を確かめる。長さだけ書いてからpanicすると、ページが中途半端に書き換わる。
        let body = &mut self.bytes[start..start + val.len()];
        body.copy_from_slice(val);
        self.set_int(offset, len);
    }

    /// 文字列はUTF-8のバイト列として格納する。不正なバイト列は置換文字に置き換わる。
    pub fn get_string(&self, offset: usize) -> String {
        String::from_utf8_lossy(self.get_bytes(offset)).into_owned()
    }

    pub fn set_string(&mut self, offset: usize, val: &str) {
        self.set_bytes(offset, val.as_bytes());
    }

    /// `strlen` バイトの文字列を格納するのに必要なバイト数(長さプレフィックスを含む)。
    ///
    /// 本書はASCII前提で「文字数」を受け取る。ここではUTF-8のバイト数で数える。
    pub const fn max_length(strlen: usize) -> usize {
        INT_BYTES + strlen
    }

    /// ページ全体のバイト列。`FileMgr` がディスクへ書き出すときに使う。
    pub(crate) fn contents(&self) -> &[u8] {
        &self.bytes
    }

    /// ページ全体のバイト列。`FileMgr` がディスクから読み込むときに使う。
    pub(crate) fn contents_mut(&mut self) -> &mut [u8] {
        &mut self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_page_is_filled_with_zeros() {
        let p = Page::new(16);

        assert_eq!(p.contents(), &[0; 16]);
    }

    #[test]
    fn an_int_reads_back_as_written() {
        for val in [0, 1, -1, i32::MAX, i32::MIN] {
            let mut p = Page::new(16);

            p.set_int(4, val);

            assert_eq!(p.get_int(4), val);
        }
    }

    #[test]
    fn an_int_is_stored_as_four_big_endian_bytes() {
        let mut p = Page::new(8);

        p.set_int(2, 0x0102_0304);

        assert_eq!(p.contents(), &[0, 0, 1, 2, 3, 4, 0, 0]);
    }

    #[test]
    fn an_int_can_occupy_the_last_four_bytes_of_a_page() {
        let mut p = Page::new(8);

        p.set_int(4, 345);

        assert_eq!(p.get_int(4), 345);
    }

    #[test]
    #[should_panic]
    fn writing_an_int_that_runs_past_the_end_panics() {
        let mut p = Page::new(8);

        p.set_int(5, 345);
    }

    #[test]
    fn bytes_read_back_as_written() {
        let mut p = Page::new(16);

        p.set_bytes(3, &[9, 8, 7]);

        assert_eq!(p.get_bytes(3), &[9, 8, 7]);
    }

    #[test]
    fn bytes_are_stored_as_a_length_followed_by_the_body() {
        let mut p = Page::new(12);

        p.set_bytes(3, &[9, 8, 7]);

        assert_eq!(p.contents(), &[0, 0, 0, 0, 0, 0, 3, 9, 8, 7, 0, 0]);
    }

    #[test]
    fn an_empty_byte_string_reads_back_as_empty() {
        let mut p = Page::from_bytes(vec![0xFF; 8]);

        p.set_bytes(4, &[]);

        assert_eq!(p.get_bytes(4), &[] as &[u8]);
    }

    #[test]
    fn bytes_that_do_not_fit_panic_and_leave_the_page_unchanged() {
        let mut p = Page::new(8);
        let before = p.clone();

        // オフセット 2 + 長さ 4 + 本体 3 = 9 バイト必要で、8バイトのページに収まらない。
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            p.set_bytes(2, &[1, 2, 3]);
        }));

        assert!(result.is_err());
        assert_eq!(p, before);
    }

    #[test]
    #[should_panic]
    fn reading_bytes_whose_stored_length_runs_past_the_end_panics() {
        let mut p = Page::new(8);
        p.set_int(0, 100);

        p.get_bytes(0);
    }

    #[test]
    #[should_panic]
    fn reading_bytes_whose_stored_length_is_negative_panics() {
        let mut p = Page::new(8);
        p.set_int(0, -1);

        p.get_bytes(0);
    }

    #[test]
    fn a_string_reads_back_as_written() {
        for val in ["", "abcdefghijklm", "日本語"] {
            let mut p = Page::new(32);

            p.set_string(5, val);

            assert_eq!(p.get_string(5), val);
        }
    }

    #[test]
    fn a_string_is_stored_as_its_utf8_bytes() {
        let mut p = Page::new(16);

        p.set_string(0, "aあ");

        assert_eq!(p.get_bytes(0), &[b'a', 0xE3, 0x81, 0x82]);
    }

    #[test]
    fn bytes_that_are_not_utf8_read_back_as_replacement_characters() {
        let mut p = Page::new(8);
        p.set_bytes(0, &[0xFF, b'a']);

        assert_eq!(p.get_string(0), "\u{fffd}a");
    }

    #[test]
    fn max_length_is_the_length_prefix_plus_the_byte_length() {
        assert_eq!(Page::max_length(0), 4);
        assert_eq!(Page::max_length(13), 17);
    }

    #[test]
    fn a_string_occupies_exactly_max_length_bytes() {
        let s = "abcdefghijklm";
        let mut p = Page::new(Page::max_length(s.len()) + 4);
        let next = Page::max_length(s.len());
        p.set_int(next, 345);

        p.set_string(0, s);

        assert_eq!(p.get_int(next), 345);
        assert_eq!(p.contents()[next - 1], b'm');
    }
}
