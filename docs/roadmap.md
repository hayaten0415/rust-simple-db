# Roadmap

本書の章に対応させて段階的に実装する。各章は CLAUDE.md の Step 1〜5(本書確認 → 設計の壁打ち → 実装 → 検証 → 振り返り)で進め、ユーザーの確認なしに次の章へ進まない。

Chapter 1、2は概要の確認にとどめる。「主な内容」は目次の節タイトルに基づく(Chapter 3のみ本文確認済み)。

## Phase 1: 基礎的なRDBMS

| # | 章 (書籍ページ) | 主な内容 | 状態 |
|---|----|------|------|
| 1 | Ch3 Disk and File Management (49–78) | BlockId / Page / FileMgr | 実装・検証済み(振り返りの確認待ち) |
| 2 | Ch4 Memory Management (79–104) | Log manager、Buffer manager | Log manager 実装・検証済み |
| 3 | Ch5 Transaction Management (105–158) | Recovery、Concurrency、Transaction | 未着手 |
| 4 | Ch6 Record Management (159–188) | Record page、Table scan | 未着手 |
| 5 | Ch7 Metadata Management (189–212) | Table / View / Stat / Index metadata | 未着手 |
| 6 | Ch8 Query Processing (213–238) | Scan、Update scan、Predicate | 未着手 |
| 7 | Ch9 Parsing (239–266) | Lexer、再帰下降パーサ | 未着手 |
| 8 | Ch10 Planning (267–294) | Plan、コスト見積り、Planner | 未着手 |
| 9 | Ch11 JDBC Interfaces (295–312) | Rustのクライアントインターフェース(簡略化可) | 未着手 |

## Phase 2: 拡張(Phase 1が動作してから)

| # | 章 (書籍ページ) | 主な内容 | 状態 |
|---|----|------|------|
| 10 | Ch12 Indexing (313–362) | Static/Extendable hash、B-tree、Index join | 未着手 |
| 11 | Ch13 Materialization and Sorting (363–396) | Temp table、Sort、Group by、Merge join | 未着手 |
| 12 | Ch14 Effective Buffer Utilization (397–418) | Multibuffer sort/product、Hash join | 未着手 |
| 13 | Ch15 Query Optimization (419–454) | 等価な問合せ木、プラン選択 | 未着手 |

## 学習時間の配分方針

重点領域(CLAUDE.md参照)から見て、学習価値が集中するのは Ch3の永続化境界、Ch4、Ch5、Ch12のB-tree、Ch14–15。
Ch7、Ch9、Ch11は定型的な実装が多い見込みなので、各章のStep 1で確認したうえで自動化・簡略化を提案する。
