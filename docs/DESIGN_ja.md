# 設計

<p align="center">
  <a href="DESIGN.md"><img alt="English" src="https://img.shields.io/badge/lang-English-8c959f"></a>
  <a href="DESIGN_ja.md"><img alt="日本語" src="https://img.shields.io/badge/lang-%E6%97%A5%E6%9C%AC%E8%AA%9E-0969da"></a>
</p>

この文書は，agent-platform がなぜ今の形をしているのかを説明する．リポジトリの内容は [README](../README_ja.md) に，各設計判断の出典は文書内のリンクにある．ほかの場所に正本がある事実（[ADR](adr/)，[protocol crate の README](../crates/github-gateway-protocol/README.md)，リンク先の Issue）は，繰り返さずリンクで示す．

## 状況

protocol 型，GitHub Gateway，`gh-gw` は実装済みで，偽の GitHub とローカルのリポジトリに対して CI でテストしている．ただし，まだ何もそれらを動かしていない．Gateway を起動し，エージェントに `gh-gw` を渡す Mac の配線は段階 3 である．この文書のそれ以外の内容は決定か計画であり，動いているソフトウェアと取り違えられそうな箇所には **Planned**（計画中）と記す．

| 部分                                                                   | 状態                                                 |
| ---------------------------------------------------------------------- | ---------------------------------------------------- |
| `github-gateway-protocol`（要求の型，ルール）                          | 実装済み，CI でテスト                                |
| GitHub Gateway（常駐プロセス）                                         | 実装済み，CI でテスト（[#291 の計画][plan]の段階 2） |
| `gh-gw`（薄い client）                                                 | 実装済み，CI でテスト（段階 2）                      |
| workflow を変える push の Step-up 承認（Mac，[#13][13] の Phase 1）    | 実装済み，CI でテスト．端末の認証表示は手動確認      |
| Mac の配線（launchd ジョブ，トークンと socket のパス，sandbox の規則） | **Planned**，段階 3（dotfiles と agent-config）      |
| エージェントから見える write トークンの廃止                            | **Planned**，段階 4                                  |
| 管理 VM のデプロイ                                                     | **Planned**，[#181][181] の一部．未着手              |

## 問題

コーディングエージェントは，作業のために GitHub を必要とする．ブランチを push し，pull request を開いて編集し，review thread に答え，CI の結果とログを読む．今のエージェントがそれをできるのは，write トークンが sandbox の中から届くからにすぎない．そのため，プロンプトインジェクションを受けたエージェントや誤動作したエージェントは，GitHub App に許された操作のすべてにそのトークンを使える．しかも，その一部（merge，approve，auto-merge の有効化）を止めているのは GitHub ではなく，スキルの文章とコマンド文字列の guard だけである（[#291][291] §1）．

したがって要件は次のとおりである．**エージェントは GitHub 上で lane の作業をでき，どのエージェントも write 認証情報を持たず，読むこともできない．**

これは，より大きなプラットフォーム（[furedea/agent-config#181][181]）の最初の部品である．1 人のオーナーが目的と権限を渡し，エージェントが隔離された環境で並列に長時間作業し，外の世界への作用は，効果ごとに検査する gateway だけを通す．構成要素は [README](../README_ja.md#構成要素) に一覧がある．GitHub Gateway は最初の Capability / Effect Gateway である．

## 中核の設計判断

**1. トークンを注入する proxy ではなく，型付きの Gateway にする．**

- 決定：常駐プロセスが write 認証情報を単独で持ち，それぞれ型付きのパラメータを持つ操作を，閉じた一覧として公開する．
- 理由：任意の要求にトークンを付ける proxy は，理解していない要求から意図を推測しなければならない．今のコマンド文字列の guard がまさにそうである．型付きの操作なら，何かを送る前に検査できる．
- 出典：[#291][291]，[決定コメント][291-decision]．

**2. 操作の一覧は閉じており，決して出さないものも，出すものと同じく設計判断である．**

- 決定：protocol README の表にある操作だけが存在し，それ以外は存在しない．push，pull request と Issue の書き込み，コメントと App 自身のコメントの編集，review thread への返信と resolve，pull request と CI の読み取り，App が push した branch の run で失敗した job の再実行である．merge，auto-merge，approve，close，branch や tag の削除，tag の push，release，workflow の dispatch，任意の REST や GraphQL の中継には，操作も field もない．
- 理由：GitHub はこれらを App に対して止めないので，出さないことが制御になる．
- 出典：[protocol README](../crates/github-gateway-protocol/README.md#operations)，[#291 §2][291]．

**3. git bundle で Gateway 自身のミラーへ push する．**

- 決定：エージェントが bundle を作り，Gateway がそれを自分の持つリポジトリへ取り込み，fsck で検査し，自分の認証情報と必須の lease で push する．エージェントの worktree の `.git/config`，フック，`core.*`，credential helper は読まない．
- 理由：エージェントのチェックアウトからの push は，エージェントの設定を Gateway の認証情報で実行してしまう．
- 出典：[#291][291]，[決定コメント][291-decision]．

**4. 読み取りを分ける：エージェントには公開 repo 限定のトークン，private の読み取りは Gateway を通す．**

- 決定：エージェントには，公開リポジトリに限った read-only トークンを渡す．private リポジトリは，Gateway の読み取り操作（`pr.read`，`run.list`，`run.view`，`run.logs`，`repo.fetch`）だけで読む．
- 理由：エージェントから見えるトークンは，誰でも読めるものだけを開けるべきである．すべての読み取りを Gateway に通すと，読み取りごとに型付きの操作が要り，任意の GET の中継に退化しやすい．全リポジトリの read トークンを渡すと，許可された egress を通じて private の内容が持ち出されうる．
- 出典：[#291 §3][291]，[決定コメント][291-decision]．

**5. GitHub の規則に任せ，重複して持たない．**

- 決定：`main protection` ruleset（pull request 必須，承認 1，`all-green`，squash のみ，force push 禁止，削除禁止），下記の step-up トークン以外のどのトークンも `workflows` 権限を持たないこと，Gateway のトークンだけが持つ `actions:write` は，GitHub が強制する．Gateway が規則を繰り返すのは，GitHub がどこでも強制するわけではない場合だけである．ruleset がない repo もありうるので，default branch と tag への push はすべての repo で拒否し，上記の出さない操作は省く．ruleset がある repo では GitHub と重なるが，これは多層防御として意図している．
- 理由：規則の複製は元の規則からずれていく．保護があると主張する設計は，誰が強制するのかを示さなければならない．
- 出典：[#291 §1][291]，[決定コメント][291-decision]．

**6. Gateway と `gh-gw` は Rust，Control Plane は TypeScript．**

- 決定：各構成要素は，その障害の性質に合う言語を使う．
- 理由：認証情報を持つプロセスは単一の静的バイナリになり，Node.js の依存ツリーを持たない．Control Plane は pg-boss のトランザクショナルなキューを使える．
- ADR: [0001](adr/0001_per_component_languages.md)．

**7. protocol の型の正本は Rust の型にする．**

- 決定：protocol は，検証付きの newtype を持つ手書きの Rust 型である．生の要求は境界で一度だけ parse し，その先ではすべての値が構築時点で妥当である．JSON Schema は，Rust 以外の利用者が現れたときにだけ（schemars で）導出する．
- 理由：schema を先に置く選択肢を実測すると，2 つ目の validator を動かさない限り，schema が禁じる要求を受理してしまった．規則そのものでもある 1 つの parser のほうが，レビューしやすい．
- ADR: [0002](adr/0002_repository_layout_and_protocol_types.md)．#181 §6 からは外れており，#181 にその逸脱を記録している．

**8. workflow ファイルを変える push は owner の承認を待ち，そのためだけに mint したトークンで push する．**

- 決定：Gateway は，新規 commit が `.github/workflows/` に触れる push を，`SHA256(RFC8785_JCS(record))` で束縛した record として保留する．owner はエージェントから届かない socket で承認し，端末で本人確認する．Gateway はその後 push を検査し直し，その repo だけに `contents` と `workflows` の write を持つトークンを mint して push し，トークンを revoke する．エージェントは承認の状態を読むことしかできない．
- 理由：エージェントのトークンに `workflows` write を与えると，プロンプトインジェクションされたエージェントが CI を変えて人目に触れずに動かせる．一方，そうした push をすべて拒否すると，owner が手で push するまでレーンが止まっていた．
- 出典：[#13][13] とその計画コメント，端末の本人確認は [ADR-0003][adr3]，[Gateway の README](../crates/github-gateway/README.md#step-up-approval)．

## 検討した代替案

| 問い                                                   | 退けた案                                                             | 退けた理由                                                                                          |
| ------------------------------------------------------ | -------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------- |
| フックで `gh` コマンドを許可リストにしないのはなぜか   | コマンド文字列から意図を推測する（今の `gh_policy.py`）              | 検査と操作で見ているものが違う．型付きのペイロードなら送るものをそのまま検査できる（[#291][291]）． |
| 今は Gateway を別の OS ユーザーで動かさないのはなぜか  | つなぎの Mac の Gateway に専用ユーザーを置く                         | 管理 VM ができるまでは使わない，とオーナーが決めた（[決定コメント][291-decision]）．                |
| すべての読み取りを Gateway に通さないのはなぜか        | R1：すべての読み取りを型付きにする，R2：全リポジトリの read トークン | R1 は GET の中継に退化する．R2 は private の内容を egress にさらす（[#291 §3][291]）．              |
| エージェントのチェックアウトから push しないのはなぜか | エージェントの worktree で Gateway の認証情報を使う `git push`       | worktree の設定が認証情報つきで実行されてしまう（[#291][291]）．                                    |
| GitHub の規則を Gateway にも写さないのはなぜか         | ruleset の検査の 2 つ目のコピー                                      | コピーはずれていく．GitHub はどのみち強制する（[#291 §1][291]）．                                   |
| JSON Schema から型を生成しないのはなぜか               | typify をコンパイル時，またはコミットしたファイルとして使う          | 2 つ目の validator が要り，信頼できる型が呼び出し順に依存した（[ADR-0002][adr2]）．                 |
| すべての構成要素を TypeScript にしないのはなぜか       | 単一の言語                                                           | 認証情報を持つ信頼境界の中に Node.js の依存ツリーが入る（[ADR-0001][adr1]）．                       |

## アーキテクチャ

### 要求のパイプライン

```mermaid
flowchart LR
    A["エージェント（OS sandbox）"] --> C["gh-gw"]
    C -->|"JSON の要求．push は bundle"| S["unix socket"]
    S --> P["protocol 型へ parse"]
    P --> G["Gateway が設定と<br/>GitHub の状態に対して検査"]
    G --> L["監査 log"]
    G --> H["GitHub<br/>残りは ruleset と App の権限が強制"]
```

- `gh-gw` は薄い client である．要求を組み立てて送るだけで，認証情報を持たず，何も判断しない．
- Gateway は，生の要求を protocol の `Request` へ一度だけ parse する．この段階で，それ自体が誤っている要求をすべて拒否する．未知の op や field，不正な branch 名，push の lease の欠落などである．規則は protocol crate にあり，Gateway が境界でそれを適用する．
- Gateway の設定や GitHub の状態を要する検査（信頼する owner，リモート branch に対する lease，bundle の検証，App が作成したものか，秘密情報，サイズ）は，parse の後に行う．どの検査をどこで行うかの表は [protocol README](../crates/github-gateway-protocol/README.md#which-checks-live-where) の 1 つだけであり，それぞれをどう行うかは [Gateway の README](../crates/github-gateway/README.md#how-the-checks-that-need-state-work) にある．
- すべての要求は，実行しても拒否しても，監査記録を残す．呼び出し元の pid と uid，操作，リポジトリ，ref または番号，ペイロードの digest，結果（GitHub が拒否したときはその status）である．

### 信頼境界（計画中）

| 側           | 持つもの                                                   | 届くもの                                                           |
| ------------ | ---------------------------------------------------------- | ------------------------------------------------------------------ |
| エージェント | 公開 repo 限定の read トークン，自分の worktree            | Gateway の socket，公開 GitHub．トークンのディレクトリには届かない |
| Gateway      | App 鍵とインストールトークン，リポジトリのミラー，監査 log | GitHub．App の権限と `actions:write` を使う                        |
| GitHub       | ruleset，App の権限，workflow ファイルの保護               | 最終的な強制                                                       |

エージェントは信頼しない入力である．そのため Gateway は，protocol 型へ parse できるまですべての要求を敵対的なものとして扱い，エージェントの worktree はデータとして扱って，設定としては扱わない．

### 現在：つなぎの Mac 上の Gateway（計画中）

管理 VM ができるまで，Gateway はオーナーの Mac 上のつなぎである（[決定コメント][291-decision]）．

```text
Mac, one OS user
  agents (Claude, Codex, Antigravity, in their OS sandboxes)
      | gh-gw
      v
  unix socket in a directory agents can reach but not write
      |
  Gateway  (launchd agent, runs as the owner)
      |-- token directory: denied to the agents' sandboxes
      '-- tokens and App key minted by a launchd job in dotfiles
      v
  GitHub
```

- Gateway は，別のユーザーではなく，エージェントと同じ OS ユーザーで動く．トークンと App 鍵は，エージェントの sandbox が読めないディレクトリに置き，socket のディレクトリはエージェントが書き込めない．分離の実体は sandbox とファイルの権限である．
- Pi と dsh は，sandbox の中で動くようになるまで起動しない（furedea/dotfiles#535）．
- 操作，検査，bundle による push は，この transport や配置に依存しないので，そのまま管理 VM へ移せる．

### 目標：管理 VM（計画中）

[#181][181] §6 では，常駐する管理 VM が制御状態と write 権限を持つ．エージェントを動かす作業 VM は read-only の GitHub integration だけを持ち，Gateway は write 権限を持つ VM に置く．VM の境界が sandbox とファイル権限による分離に取って代わり，後述のつなぎ構成の穴がなくなる．作業 VM が Gateway へどう到達し，Gateway が呼び出し元をどう認証するかは**未決定**である．

## 検証

実装済みで，すべての pull request で CI が実行するもの：

- protocol crate には，すべての op の正常な例と拒否されるべき例，表現できてはならない操作の一覧，そして有効な例のどの object に未知の property を足しても parse に失敗するというテストがある（[README](../crates/github-gateway-protocol/README.md#examples)）．
- 偽の GitHub とローカルの bare リポジトリに対する Gateway の統合テスト．すべての操作と Gateway 側のすべての検査を対象とし，lease が一致しない push の拒否も含む（[README](../crates/github-gateway/README.md#tests)）．
- 動いている Gateway に対する `gh-gw` のエンドツーエンドテスト．すべてのサブコマンドと主な拒否を対象とする．そのうちの 1 つは，フック，`core.fsmonitor`，`core.sshCommand`，`credential.helper`，`uploadpack.*` などのプログラム設定を汚染した worktree から push し，そのどれも実行されず，Gateway のトークンがエージェントや push した object から見える場所のどこにも現れないことを示す（[README](../crates/gh-gw/README.md#tests)）．
- 警告を拒否する clippy，rustfmt，`cargo test`，cargo-deny，cargo-machete，そして Nix の package `github-gateway` と `gh-gw` を評価する `nix flake check`．

計画中で，[#291][291] の受入条件を契約とするもの：

- 各プロバイダの sandbox から，write トークンと App 鍵を，ファイル，環境変数，`gh auth token`，`git credential fill`，`/proc` と `ps` のどれでも読めないこと．
- 出さない操作がそれぞれ，実際の構成で Gateway か GitHub に拒否されることが示されること．今の protocol が示すのは，どれも表現できないことだけである．
- 切り替えの後，旧トークンと旧 App 鍵がもう使えないこと．

## 既知の制約

- **Gateway はまだ使われていない．** Gateway と `gh-gw` は実装してテストしたが，Mac の配線（段階 3）は存在しないので，エージェントは今も，自分から見える write トークンを使っている．段階 4 でこれを廃止するのは，Gateway を使い始めた後である．
- **つなぎ構成の穴．** Claude の `excludedCommands`（`herdr *`，`hc *`，`t3 thread *`，`docker *`，`agent-desktop *`，`agent-browser *` など）は sandbox の外で動くので，これを使うセッションはトークンを読める．今それを止めているのは Claude の権限判定だけである．オーナーは，#181 の VM 構成になるまでこれを受け入れた（[決定コメント][291-decision]）．
- **同じ OS ユーザー．** Gateway がオーナーとして動く間は，そのユーザーとして sandbox の外で動くものは，Gateway が読めるものを読める．これは同じ穴を反対側から見たものである．
- **Pi と dsh** には OS の sandbox がない．furedea/dotfiles#535 で包むまで起動しない．
- **GitHub 側の規則は，読んだだけで試してはいない．** ruleset と App の権限は，2026-12-01 に `gh api` で読んだ．`bypass_actors`，branch protection の設定，push protection の状態は admin 権限が要り，見えなかった（[#291 §1][291]）．workflow ファイルの push が拒否されることは GitHub の文書によるもので，これらのリポジトリでは実測していない．
- **公開 repo 限定の read トークンは，設計上エージェントから見える．** 誰でも読めるものだけを開ける．private リポジトリは Gateway を通してだけ読めるので，private リポジトリでの lane は，それらの読み取り操作に依存する．
- **`run.rerun_failed` には，まだ付与していない権限が要る．** App に `actions:write` を追加する必要があり，それを要求するのは Gateway のトークンだけである．操作は，App が push した default 以外の branch の run に限る．
- **秘密情報の検出は，パターンによる検査**（本文と push するファイル）であり，保証ではない．
- **parse のエラーは粗いことがある．** field をまたぐ規則では，serde は field ではなくそれを含む object を報告する（[ADR-0002](adr/0002_repository_layout_and_protocol_types.md#consequences)）．

[181]: https://github.com/furedea/agent-config/issues/181
[291]: https://github.com/furedea/agent-config/issues/291
[291-decision]: https://github.com/furedea/agent-config/issues/291#issuecomment-7304136370
[plan]: https://github.com/furedea/agent-config/issues/291#issuecomment-7305650314
[13]: https://github.com/furedea/agent-platform/issues/13
[adr1]: adr/0001_per_component_languages.md
[adr2]: adr/0002_repository_layout_and_protocol_types.md
[adr3]: adr/0003_owner_verification_with_local_authentication.md
