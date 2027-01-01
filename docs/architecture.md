# Architecture

下の層から順に積み上げる。各層は、すぐ下の層だけを使う。

```
 Ch11  Client interface
 Ch10  Planner            ── Ch15 Query optimization
 Ch9   Parser
 Ch8   Query processing   ── Ch12 Index / Ch13 Sort / Ch14 Multibuffer
 Ch7   Metadata
 Ch6   Record
 Ch5   Transaction (recovery + concurrency)
 Ch4   Log manager / Buffer manager
 Ch3   File manager
 ────  OS file system
```

本書と異なる設計は `decisions/` に記録する。
