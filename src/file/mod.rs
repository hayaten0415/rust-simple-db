//! Chapter 3: ファイルマネージャ(本書 3.5節, pp. 66–73)。
//!
//! OSのファイルを「固定長ブロックの列」として見せる層。エンジンの中でOSのファイルシステムに
//! 触れるのはこのモジュールだけで、上位層はブロック単位の読み書きしか行わない。

mod block_id;
mod file_mgr;
mod page;

pub use block_id::BlockId;
pub use file_mgr::FileMgr;
pub use page::Page;
