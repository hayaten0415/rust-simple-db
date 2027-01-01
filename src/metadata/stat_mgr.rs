use std::collections::HashMap;
use std::io;
use std::sync::{Arc, Mutex};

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

#[derive(Default)]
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
        let sm = Self {
            tbl_mgr,
            state: Mutex::new(State::default()),
        };
        sm.refresh(&mut sm.lock(), tx)?;
        Ok(sm)
    }

    pub fn get_stat_info(
        &self,
        tblname: &str,
        layout: Arc<Layout>,
        tx: &Transaction,
    ) -> io::Result<StatInfo> {
        let mut state = self.lock();
        state.num_calls += 1;
        if state.num_calls > REFRESH_INTERVAL {
            self.refresh(&mut state, tx)?;
        }
        if let Some(si) = state.table_stats.get(tblname) {
            return Ok(*si);
        }
        let si = measure(tblname, layout, tx)?;
        state.table_stats.insert(tblname.to_string(), si);
        Ok(si)
    }

    fn refresh(&self, state: &mut State, tx: &Transaction) -> io::Result<()> {
        state.table_stats.clear();
        state.num_calls = 0;
        for tblname in self.tbl_mgr.table_names(tx)? {
            if let Some(layout) = self.tbl_mgr.get_layout(&tblname, tx)? {
                let si = measure(&tblname, Arc::new(layout), tx)?;
                state.table_stats.insert(tblname, si);
            }
        }
        Ok(())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .expect("a thread panicked while holding the statistics")
    }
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
