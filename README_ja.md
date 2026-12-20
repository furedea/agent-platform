# agent-platform

<p align="center">
  <a href="README.md"><img alt="English" src="https://img.shields.io/badge/lang-English-8c959f"></a>
  <a href="README_ja.md"><img alt="日本語" src="https://img.shields.io/badge/lang-%E6%97%A5%E6%9C%AC%E8%AA%9E-0969da"></a>
</p>

agent-platform は，1 人のオーナーに代わってコーディングエージェントを動かす基盤である．要求を受け付け，隔離した環境でエージェントを実行し，検査を通る gateway だけを経由して外の世界に作用させ，何が起きたかを記録する．「プラットフォーム」は CNCF の意味，つまり利用者に提供する機能の集まり全体で使っている．Interface はその一部である．設計は [furedea/agent-config#181](https://github.com/furedea/agent-config/issues/181) にある．

ここで最初に作る構成要素は GitHub Gateway（[furedea/agent-config#291](https://github.com/furedea/agent-config/issues/291)）である．GitHub の write 認証情報を単独で持つ常駐プロセスで，型付きの操作を閉じた一覧として公開する．そのためエージェントはトークンの取得，レビュー承認，マージする SHA の指定，任意の API 呼び出しの中継ができない．

Gateway は workflow ファイルを変更する push と，作成済みの Issue に `agent:run` を追加する編集の際に本人確認する．Issue はまずこのラベルを付けずに作成する．詳しくは [Gateway の本人確認](crates/github-gateway/README.md#step-up-approval) を参照．

このプラットフォームと Gateway がなぜこの形をしているのか，何を作り，何がまだ計画にすぎないのかは [docs/DESIGN_ja.md](docs/DESIGN_ja.md) にある．

## 構成要素

#181 §3 の論理的な構成要素．箱は責務であり，必ずしもサービスではない．

| 構成要素                    | 責務                                                                                                               | 状況                                                                   |
| --------------------------- | ------------------------------------------------------------------------------------------------------------------ | ---------------------------------------------------------------------- |
| Interface                   | 認証済みの要求，指示，承認，取り消しを受け付け，ジョブの状態を表示する                                             | 未着手                                                                 |
| Control Plane               | 目的と grant を保持し，実行，待機，復旧，検証，昇格を調整する                                                      | 未着手                                                                 |
| Durable State               | ジョブ，実行，grant，操作の意図，成果物，承認の正本                                                                | 未着手                                                                 |
| Agent Runtime adapters      | 固定したプロトコルプロファイルを通じて，エージェントの harness（モデル呼び出し，コンテキスト，ツール利用）を動かす | 未着手                                                                 |
| Isolated Execution          | 生成または取得したコードを，制約した環境で実行する                                                                 | 未着手                                                                 |
| Capability / Effect Gateway | 主体，リソース，アカウント，ペイロード，失効，予算を検査し，許可された効果だけを実行する                           | GitHub Gateway と `gh-gw`：実装済み，配線は未実施（[crates](crates/)） |
| Verification                | 固定した候補を，信頼できる基準と独立した観測で検証する                                                             | 未着手                                                                 |
| Promotion Policy            | 検証済みの候補を共有先へ昇格してよいかを決める                                                                     | 未着手                                                                 |
| Knowledge                   | 出典と根拠のある主張を，採用，訂正，失効とともに保持する                                                           | 未着手                                                                 |

これらの構成要素のデプロイ（管理 VM，ストレージ，バックアップ）もここに置く．

## 何を含み，何を含まないか

含むもの：

- 上の構成要素，そのプロトコル，そのデプロイ（`deploy/`）．

含まないもの：

- エージェント向けの指示，スキル，フック，権限の宣言：furedea/agent-config．
- それらを各 harness の設定へ生成すること：furedea/agent-harness．
- オーナーの Mac の設定：furedea/dotfiles．

## 構成

| パス                | 内容                                                                             |
| ------------------- | -------------------------------------------------------------------------------- |
| `crates/`           | Rust の crate（Gateway，`gh-gw`，protocol 型，owner の本人確認，テスト用の代役） |
| `packages/`, `web/` | TypeScript のパッケージ（Control Plane）とブラウザ UI．着手するときに追加する    |
| `deploy/`           | デプロイ設定．最初の構成要素をデプロイするときに追加する                         |
| `docs/adr/`         | Architecture Decision Record                                                     |
| `models/quint/`     | Gateway の性質の Quint モデル．手で検査する（[手順](models/quint/README.md)）    |

各構成要素がその言語を使う理由は [ADR-0001](docs/adr/0001_per_component_languages.md) に，構成と protocol 型を Rust で書く理由は [ADR-0002](docs/adr/0002_repository_layout_and_protocol_types.md) にある．

## 開発

```sh
nix develop
cargo test
```

CI は clippy，rustfmt，テスト（protocol の例，Gateway の統合テスト，`gh-gw` のエンドツーエンドテスト），cargo-deny，cargo-machete，`nix flake check` を実行する．

Nix で Gateway と 2 つの CLI，T3 ワークフローを配布する．CI 用の設定，終了コード，`homeManagerModules.default` の利用例は[自動マージの手引き](docs/auto_merge.md)を参照．

```sh
nix build .#github-gateway
nix build .#gh-gw
nix build .#gh-auto-merge .#t3-workflows
```

## ライセンス

[MIT](LICENSE)
