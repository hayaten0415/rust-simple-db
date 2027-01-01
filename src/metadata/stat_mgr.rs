use std::collections::HashMap;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard};

use crate::metadata::TableMgr;
use crate::record::{Layout, TableScan};
use crate::tx::Transaction;

/// この回数を超えた呼び出しで、全部の表を数え直す。
const REFRESH_INTERVAL: u32 = 100;

/// プランナーがコストを見積もるための、表の大きさ。数えた時点の値で、正確とは限らない。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatInfo {
    num_blocks: usize,
    num_recs: usize,
}

impl StatInfo {
    pub fn blocks_accessed(&self) -> usize {
        self.num_blocks
    }

    pub fn records_output(&self) -> usize {
        self.num_recs
    }

    /// 値は数えていない。どのフィールドも、レコードの3分の1ほどが異なる値だと仮定する。
    pub fn distinct_values(&self, _fldname: &str) -> usize {
        1 + self.num_recs / 3
    }
}

struct State {
    table_stats: HashMap<String, StatInfo>,
    num_calls: u32,
}

/// 表ごとの統計をメモリに持つ。更新のたびには直さず、ときどき全部を数え直す。
pub struct StatMgr {
    tbl_mgr: Arc<TableMgr>,
    state: Mutex<State>,
}

impl StatMgr {
    pub fn new(tbl_mgr: Arc<TableMgr>, tx: &Transaction) -> io::Result<Self> {
        let table_stats = measure_all(&tbl_mgr, tx)?;
        Ok(Self {
            tbl_mgr,
            state: Mutex::new(State {
                table_stats,
                num_calls: 0,
            }),
        })
    }

    // 表を数える間は、Mutexを持たない。数える処理は、ほかのトランザクションのロックを
    // 待つことがあり、その間、統計を使いたい全員を止めてしまうため。
    pub fn get_stat_info(
        &self,
        tblname: &str,
        layout: Arc<Layout>,
        tx: &Transaction,
    ) -> io::Result<StatInfo> {
        if self.count_call() {
            // 全部そろってから入れ替える。数えている間と、途中で失敗したときは、
            // 前の統計がそのまま使われる。
            let table_stats = measure_all(&self.tbl_mgr, tx)?;
            self.lock().table_stats = table_stats;
        }
        let known = self.lock().table_stats.get(tblname).copied();
        if let Some(si) = known {
            return Ok(si);
        }
        let si = measure(tblname, layout, tx)?;
        self.lock().table_stats.insert(tblname.to_string(), si);
        Ok(si)
    }

    /// 全部を数え直す番なら、回数を0に戻して `true` を返す。
    /// 数え直しが失敗しても、次に試すのは100回先になる。
    fn count_call(&self) -> bool {
        let mut state = self.lock();
        state.num_calls += 1;
        let due = state.num_calls > REFRESH_INTERVAL;
        if due {
            state.num_calls = 0;
        }
        due
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .expect("a thread panicked while holding the statistics")
    }
}

fn measure_all(tbl_mgr: &TableMgr, tx: &Transaction) -> io::Result<HashMap<String, StatInfo>> {
    let mut table_stats = HashMap::new();
    for tblname in tbl_mgr.table_names(tx)? {
        if let Some(layout) = tbl_mgr.get_layout(&tblname, tx)? {
            let si = measure(&tblname, Arc::new(layout), tx)?;
            table_stats.insert(tblname, si);
        }
    }
    Ok(table_stats)
}

fn measure(tblname: &str, layout: Arc<Layout>, tx: &Transaction) -> io::Result<StatInfo> {
    let mut num_recs = 0;
    let mut scan = TableScan::new(tx, tblname, layout)?;
    while scan.next()? {
        num_recs += 1;
    }
    Ok(StatInfo {
        num_blocks: scan.block_count()?,
        num_recs,
    })
}
