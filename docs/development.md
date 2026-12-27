# 開発環境

## 必要なもの

- Python 3.12以降
- Rust（stable）。Rustのkernelを作るのに使います
- Git
- ローカルWeb画面を使う場合はbrowser
- Node.jsは任意。JavaScript構文をローカル確認するときと、WASMの中核を確かめるときだけ必要

repository rootからpackage、test、lint用toolを導入します。

~~~shell
python -m venv .venv
source .venv/bin/activate
python -m pip install -e ".[dev]"
~~~

Windows PowerShellの場合:

~~~powershell
py -3.12 -m venv .venv
.\.venv\Scripts\Activate.ps1
python -m pip install -e ".[dev]"
$env:SHELTERSIM_LLM_MODE = "offline"
~~~

Claude連携は python -m pip install -e ".[dev,llm]" で追加します。続けて、次の「Rustのkernel」の手順でkernelを導入します。

## Rustのkernel

Rustのkernel（`native/`）は必須です。Rust（stable）とmaturinで作って導入します。導入しないと、`sheltersim`を読み込むときにImportErrorになります。

~~~shell
python -m pip install "maturin>=1.7,<2"
maturin build --release -m native/Cargo.toml --out native-dist
python -m pip install --no-index --find-links native-dist sheltersim-native
python -c "import sheltersim.native"
~~~

kernelの構成と確認の道具は[native/README.md](../native/README.md)と[rust-port.md](rust-port.md)にあります。

Rustの書式はrustfmtで揃えます（#367）。設定は`native/rustfmt.toml`で、workspaceのすべてのcrate（kernel、中核、WASM）に効きます。rustfmtを入れる前の長い行の書き方に近づけるため、1行を160桁まで、各要素も1行に収まるまで詰める設定（`use_small_heuristics = "Max"`）にしています。Rustを変えたら、commitの前に整形します。CI（`PRの確認`）の`書式・規則`のjobは`--check`で差分がないことを確かめます。`native/core/tools/`のPythonが書き出す表（`casefold.rs`・`classes.rs`・`printable.rs`・`digits.rs`）は、書き出しの形をテストが比べるので、読み込む`mod`に`#[rustfmt::skip]`を付けて整形の対象から外しています。新しく表を書き出すときも同じにします。

~~~shell
rustup component add rustfmt
cargo fmt --manifest-path native/Cargo.toml --all
cargo fmt --manifest-path native/Cargo.toml --all -- --check
~~~

### ブラウザー向けのWASM（試作）

中核（`sheltersim_core`）は、ブラウザーのWASMでも同じ計算をします（#132の段階4、#244）。JSとの窓口は`native/wasm/`（`sheltersim_wasm`、wasm-bindgen）です。作るには、wasm32のtargetと、crateと同じ版のwasm-bindgenのCLI（`native/wasm/Cargo.toml`の`wasm-bindgen = "=…"`）が要ります。Node.jsで確かめるときはNode.jsも要ります。

~~~shell
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.129 --locked
cargo build --manifest-path native/Cargo.toml -p sheltersim_wasm --target wasm32-unknown-unknown --release
wasm-bindgen --target nodejs --out-dir wasm-pkg native/target/wasm32-unknown-unknown/release/sheltersim_wasm.wasm
node native/wasm/tests/node_digests.mjs wasm-pkg
~~~

最後のcommandは、`native/core/tests/data/tick_core.json`の世界をWASMで進め、#430より前に記録したdigestになることを確かめます（`native/core/tests/tick_core.rs`がネイティブのbuildで確かめるのと同じ値です）。CI（`PRの確認`）の`ブラウザー版の計算`のjobも同じことをします。

シナリオの画面の文の読み取り（APIキーなし）も中核にあります（`sheltersim_core::scenario::text`、#294）。WASMでは`parseScenarioText(text)`が、サーバーの`parse_scenario_text`がofflineのrouterで返すもの（requestのdump、`missing_fields`、`source`、`warnings`、`input_sha256`）をJSONで返します。条件の入力の確かめとdumpは`scenarioRequest(bytes)`です（#295の中核の`InitialScenarioRequest`。`input_sha256`も返します）。正規表現は、Pythonの`re`と同じ一致になるよう手で照合します。`\d`・`\s`・`\w`の文字の表（`native/core/src/text/classes.rs`）は`python native/core/tools/regex_classes_table.py`で作り直します。`tests/unit/llm/test_region_prepare.py`がPythonと比べ、`node native/wasm/tests/node_scenario_text.mjs wasm-pkg`がコーパスの文で確かめます。

Scenarioから0分の世界を作る処理も、中核にあります（`sheltersim_core::initial::entry`、#249、#429）。Scenarioの正準JSONを渡すと、Runが始まる世界の書き出し（entry）のbytesを返します。WASMでは`initialEntry(scenarioBytes)`で、返したbytesを`new Simulation(entry)`に渡して進めます。どのScenarioでも、世界（行、予定イベント、名前空間と、世界全体の検証`validate::world`）、ホストが読む節（`initial::sections`）、Runの方策・管理・イベントのhandler（`initial::policies`）、経路の容量、区画のつながりは中核が作ります。作れないScenarioには、種類と文のある誤りを返します。新しいRunの記録（`model_versions`（`model_signatures`）とevidenceの答え。`initial::model_versions`・`initial::evidence`、WASMの`modelVersions`・`runEvidence`、#301）も、どのScenarioでも中核が作ります。そのために読む導入済みのコードの目録は2つです。Scenarioが選べるモデルの目録（Model Catalog）は`native/core/src/validate/model-catalog.json`で、モデルの定義（式、参照、出典、版、係数の単位と範囲）、既定のモデル、モデル一式（suite）を持ちます。これが唯一の写しで、中核の検証・モデルの署名・evidenceと、PythonのScenarioの作成（`sheltersim_native.model_catalog`、`sheltersim_native.selected_models`を`contracts/policies.py`が読む、#475）が使います。定義はモデルの署名に入るので、変えると新しいRunの`model_versions`が変わります。ほかの演算子とevidenceの目録・出典・文は`native/core/src/initial/records.json`にあります。PyO3では`sheltersim_native.initial_entry(scenario_bytes)`がentryのbytesを返し、`PlainRun.from_scenario(scenario_bytes)`がその世界から始まるRunを作ります。`tests/integration/test_initial_corpus.py`は、`fixtures/initial_corpus.json.xz`のどのScenarioでも、entryと新しいRunの記録が#430より前に記録したbytes（のsha256）になること、Runの世界を作るときに断られる設定には記録した種類と文の誤りになることを確かめます。このコーパスは、#430より前のofflineのテストが作ったScenarioを設定の組み合わせごとに1つずつ集めたもので、集め直す道具はありません（`tests/support/initial_corpus.py`）。`native/core/tests/initial.rs`と`node native/wasm/tests/node_initial.mjs wasm-pkg`は、`native/core/tests/data/initial_worlds.json`の生成Scenarioで、entryと、それを進めた世界のdigestが記録した値になることを確かめます。

ある分の地図と指標（frame、APIの`TimelineFrame`）は、中核が作ります（`sheltersim_core::frame`、#264）。WASMでは`Simulation.frame(runId, branchId, computedUntil, stateHash)`が、frameの正準JSONのbytesを返します。`stateHash`を渡さないときは、世界のdigest（`Simulation.stateDigest()`、中核の`PlainRun::state_digest`）を入れます。`replay-frames`のframeは`Simulation.replayFrame(runId, branchId, computedUntil)`で作り、`state_hash`は`null`です（中核の`frame::StateHash::Omitted`、#500）。7日・100人の例の後半では、digestの計算が1つのframeの時間の約8割を占め、比較の再生（毎分2つのframe）が選んだ速さに追いつかなかったためです。同じ理由で、画面・PDF・質問のどれも読まない欄（人ごとのケアの記録`people[].care_history`、人どうしの関係と交流`social`、記録の保持の説明`recorded_history`）はframeに入れません。後半のframeの7割強（約1.5 MB）を占めていました。digestは、ログを1件ずつhashに流して求め、世界全体のJSONは作りません。ログは追記だけなので、Run（`PlainRun`）はログの128件ごとの塊のhashと途中の塊のhashの状態を持ち続け、次のdigestでは増えた記録だけを流します（`canonical::state_digest_with`、#266）。最初のdigest（作った直後や途中の点から戻した直後）だけがログ全体を読みます。値は変わりません。計った時間は#266に記録しています。`node native/wasm/tests/node_frames.mjs wasm-pkg`は、`native/core/tests/data/frames.json`の世界と分で、WASMのframeとdigestが記録した値（digestは#430より前の記録、frameは#500で外した欄のない形で記録し直したもの。`native/core/tests/frames.rs`と同じ）になることと、`replayFrame`が`state_hash`のほかは`frame`と同じことを確かめます。CIの`ブラウザー版の計算`のjobも実行します。

介入の文の読み取りに渡す世界の要約（`ScenarioSummary`、#302）も中核が作ります（`sheltersim_core::summary`）。WASMでは`Simulation.scenarioSummary()`が、要約の正準JSONのbytes（`summary::scenario_summary`）を返します。serverの`intervention-preview`と同じく、既定のzoneはzoneが1つの世界のそのzone、開始日は`null`です。世界は変えません。施設の`active_occupancy`（使用中の人数）は、停止の直後のように止まった台を使い終わっていない人がいる分には`working_units`（稼働数）を上回ることがあり、要約は世界の検証と同じく設置数（`capacity`）で抑えます（#188、#631）。`node native/wasm/tests/node_summaries.mjs wasm-pkg`が、`native/core/tests/data/summaries.json`の世界と分で、#430より前に記録した要約と同じbytesになることを確かめます。CIの`ブラウザー版の計算`のjobも実行します。

画面の入力からシナリオを作る処理（#299）も中核にあります（`sheltersim_core::scenario::builder::build`）。WASMでは`buildScenario(request, research, inputSha256, extractionSource)`が、requestのJSONのbytes（条件の入力ならPOSTされたrequest、文なら文の読み取りが作ったrequest）、地域の調べのJSONのbytes（`RegionResearchResult.model_dump(mode="json")`）、`provenance.scenario_input`の値（`inputSha256`が空なら、requestのdumpの正準JSONのsha256）から`BuiltScenario`を返します。`scenario()`はシナリオの正準JSONのbytes（sha256が`approvedHash`）、`facilityDesign()`・`request()`は正準JSON、`warnings()`・`approvalBlockers()`はJSONの配列、`geometryHash`・`canStart`です。warningsは組み立ての分だけで、文の読み取りのwarningsは窓口が前に足します。ブラウザーが計算しない項目は`browser_unsupported: `、Pythonが400で断る入力は`builder_refused: `で始まるErrorになります。`node native/wasm/tests/node_scenarios.mjs wasm-pkg`が、シナリオのコーパス（`native/core/tests/data/scenario_corpus.json`）でserverの答えと同じになることを確かめます。CIの`ブラウザー版の計算`のjobも実行します。
介入のEffectProgram（#304）は、`effectProgramDump(bytes)`がprogramを契約で読んで既定値を補った正準JSONを返し（`program::EffectProgram::of_json`と`dump_json`。そのsha256が承認のhash`approved_program_hash`）、`Simulation.validateEffectProgram(bytes)`が今の世界でのprogramの問題をJSONの文字列の並びで返します（`program::validate`）。文から読み取る6つの作用（`facility_outage`、`add_staff`、`add_toilet`、`water_outage`、`add_evacuees`、`depart_evacuees`）だけを確かめます。世界全体の検証（E6、#250）はしません。追加するトイレの置き場所は、世界の写しの上で確かめ、世界は変えません。予定に入れるのは`Simulation.applyEffectProgram(bytes)`（`program::schedule`、#305）です。`node native/wasm/tests/node_programs.mjs wasm-pkg`が、`native/core/tests/data/programs.json`の例で、#430より前に記録した値と同じになることを確かめます。

ブラウザーの経路（`PlainRun`）は、イベントのログの記録を正準JSONではなく、binaryの形で持ちます（`EventLog::pack_records`、`events::packed`、#252）。記録の`EventRow`と結果を、そのまま詰めた形です。文字列は表の番号にし、「接頭辞＋番号」のIDは接頭辞の番号と数に分けます。正準JSONは、digest、`find_record`、書き出しのときに、記録のbytesを持つときと同じ書き手で作るので、bytesは同じです。指標の標本も、`MetricSample`の欄をそのまま詰めて持ちます（`plain::MetricSamples`）。数の根拠になったIDの一覧（`source_ids_json`）は、値として詰めて書き戻したときに同じ文字列になる場合だけ詰め、そうでなければ文字列のまま持ちます。計ったメモリと保存の大きさは#132と#138に記録しています。digestは、ログ全体のJSONを作らずに、記録を1件ずつ読んで求めます。指標のdigestは、標本を取るたびに進めておきます。

ブラウザーは、Runを計算しながら、そのサイト専用の保存（OPFS）に残します（#252）。WASMは専用のWorkerで動かし（`native/wasm/js/run_worker.mjs`）、Runのフォルダーに追記だけの2つのファイルを書きます。`data.pack`は保存する部分の集まりで、各部分を`CompressionStream("deflate-raw")`で縮めて追記します。`journal.jsonl`は目録で、1行ごとに部分の場所、縮める前のsha256、行のJSONのsha256を書きます。最初の`run`の行は、形（`sheltersim-run-v7`）、Runを計算したモデルの版（`model_versions`）とエンジンの版、縮め方の名前（`deflate-raw`）、途中の点の間隔（360分）を持ちます。残すのは、0分の世界（書き出し）、ログと指標の表と塊（塊は閉じるたびに書きます）、途中の点（下の段落、6時間ごとと最後）、最後の時点の世界（ログ以外の部分）、終わりの行（分とdigest）と、結果への質問の会話（終わりの行の後）です。読み戻しは、hashの合わない最後の行と目録にない部分を捨て、各部分のsha256を確かめてから、中核の読み手（`sheltersim_core::archive`）でログ、指標、世界のdigestを求め、終わりの行と比べます。上のNodeのテスト（`node_digests.mjs`）は、メモリーの置き場に書いて読み戻すことも確かめます。

この保存の形は中核にあります（`sheltersim_core::run_store`、#368。形の詳しい説明はそのモジュールの冒頭にあります）。目録の行の型と読み書き（JSON、tab、sha256、改行。書きかけの行で読むのを止める規則。知らない鍵や、それまでに保存した表・塊・記録の数と合わない行は誤り）、書き手が決めること（`advance`の後にどの部分を書くか、途中の点をいつ残すか、`saved`と`end`の行に何を書くか、分岐で作ったRunの行、保存する前の機微な文字列の確かめ）、読み手が決めること（形と何のRunか、各部分の場所、ある分以前で一番近い点、戻すときに読む表と塊、分岐の子が親の部分を読む範囲、分岐の分より前の分を断ること、縮める前のbytesのsha256の確かめ）は中核が行い、ファイルを開いて読み書きすることと、縮めることと戻すことは、呼ぶ側（ブラウザーでは`native/wasm/js/run_store.mjs`、後でPython）が行います。中核はI/Oをしません。WASMの窓口は`RunWriter`（書く物を順に並べ、行を作る）、`Journal`（1つの目録を読み、先頭と切り戻しを決める）、`Chain`（分岐の子の目録とその親の目録をつなぎ、飛ぶ先と読む部分を決める）、`VerifyRun`（読み戻しの確かめ）、`Seeker`（分へ飛ぶ手順。下の段落）、`modelStatus`（モデルの版の比べ）です。`native/core/tests/stored_runs.rs`は、ブラウザーが書いた小さなRunの目録（`native/core/tests/data/stored_runs/`）を読み、各行を同じbytesに書き直せること、古い形の誤り、LLMの口のつなぎ方の行（`llm_link`）、形v6のRunを今も読めること、書きかけの行、hashの合わない行、形にない行、先頭のhashが縮め方によらないこと、先頭・切り戻し・飛ぶ先・戻すときに読む部分、分岐の子が親の部分を読むこと、会話・LLMのテープの数、機微な文字列の確かめ、モデルの版の比べ、途中の点の時刻を確かめ、同じRunから同じ目録と`data.pack`を書けることを確かめます。目録には縮めた部分の場所と長さが入り、zlibの版で変わりうるので、このfixtureは縮める代わりにdeflateのstored blockで書きます。`node native/wasm/tests/node_stored_runs.mjs wasm-pkg`は、ブラウザーの書き方（`runAndStore`、計算するRun、介入の分岐とその親）で同じRunを書き、目録と`data.pack`がfixtureと同じbytesであることを確かめます。それぞれのRunを、最初の分とその次、各点とその7分後、終わりへ飛ばした世界のdigestも`seeks.json`と比べます。`native/store`の`cargo test`（`tests/browser_runs.rs`）は、同じRunを置き場の読み手で同じ分へ飛ばし、同じdigestになることを確かめます（#501）。モデルや形を変えて値が動くときは、`--write`を付けて書き直します。同じフォルダーの`computed_v6.journal.jsonl`は、形v7にする前のコードが書いた`computed`の目録です。形v6のRunを今も読めて、そのまま続きを計算できることを中核のテスト（`stored_runs.rs`、`compute.rs`）が確かめるために残していて、`--write`では書き直しません。CIの`ブラウザー版の計算`のjobも実行します。

中核は、ブラウザーのRunを途中の分から計算し直せるよう、その分の状態を残し（`PlainRun::saved_point`）、そこから戻せます（`archive::Restore`、`PlainRun::restore`、#251）。残す点（`archive::SavedPoint`）は、版つきのbinaryで、ログ以外の世界（`archive::world_parts`）と、その分までのログの記録と指標の標本の数を持ちます（版2。版1は契約の数え（`PlainHost::contracts`）も持っていました。中核の契約がpydanticと同じに答えるようになって数えを外しました（#346）。版1の点は形v4までのRunにしかないので、#368で読むのをやめました）。乱数は世界のseedから決まり、IDの採番・予定イベント・モデルの状態は世界の部分にあります。図面は世界のoverlayから作り直し、活動中の行動はログから作り直します（`ActiveActions::of_log`）。途中の分の世界から始めるRun（`PlainRun::of_entry`。fixtureの世界など）も、同じくログから活動中の行動を作り直すので、その分に戻したRunと同じに進みます（#667）。人の経路のrouterは残さず、要るときに世界の表から作ります。図面を変えるイベント（`effect_program_geometry`など）のある分のdispatchでは、イベントの前に人のrouterを作っておき、同じdispatchの後のイベント（帰りの歩きなど）は変える前の図面で経路を引きます。そのため、前の分にrouterを作ったRunと、その間に戻したRunが同じ経路を引きます（#664）。世界の表の並びは、戻したRunではIDの順で、計算を続けたRunでは介入が足した施設（`add_toilet`）が次のトランザクションまで最後にあります。そのため、トイレや資源の施設を選ぶ規則（`travel::select`）は、表の並びではなくIDの順に候補の経路を調べ、容量待ちを記録します（#665）。ログと標本は写しません。戻すときは、保存したログと標本の表と塊を順に読み、残す点の数までを取ります。版2のほかの残す点は読まず、誤りにします。`native/core/tests/archive_store.rs`が、1日のRunの6時間ごとの点に戻して同じdigestになること、途中の点から終わりまで進めて同じdigestになることを確かめます。

ブラウザーのRunは、途中の点を`saved`の部分として、既定で6時間（360分）ごとと最後に残します（`runAndStore`の`saveEvery`、0で残さない。#263）。目録の行は、点の分、記録と標本の数、会話・LLMのテープの数、点の版、それまでに保存したログと標本の塊の数を持ちます。分へ飛ぶときは（`RunReader.open`のあと`seek(minute)`）、その分以前で一番近い点に戻し、保存したログと標本を点の数まで読んでから、残りの分（最大359 tick）を計算します。点がなければ0分の世界から計算します。LLMの口をつないで計算したRunは、口のつなぎ方（offlineかどうかと、問い合わせの上限`llm::Limits`）を目録の`llm_link`の行に残します（つなぎ方が変わるたびに、そのつなぎ方で計算した分の部分より前に1行。口をつないだことのないRunにはありません）。分へ飛ぶときは、戻した行より後の分を計算したときのつなぎ方で口をつなぎ直し、残りの分の問い合わせに、点が数えた件数より後のテープで答えます。まだ1件も問い合わせていないRunにも口をつなぎ直します。口のある計算は、問い合わせを見送った件数を世界に数えるためです（#628）。上限も目録のものを使うので、既定と違う上限で計算したRunも同じ世界に戻ります（#629）。Providerは呼びません。この手順は中核の`sheltersim_core::compute::Seeker`の1つだけです（#501）。ブラウザーの`RunReader.seek`、ローカル版・VM版の`StoredRun::seek_with`、計算の段取り（`Procedure`の続きの計算と分岐）が同じ手順を使います。`Seeker`は次に読む部分を名指し、呼ぶ側はそれを読んで戻したbytesを渡すだけです。資源の台帳のある世界の指標の標本は、その時点の台帳の指標の列（水と食事の初期量・配送・提供・損失・残り・予約。ネイティブの経路の`resource_snapshots`）も持ちます（#266）。台帳の列を持つ標本は1 byte目が1で、持たない標本は1 byte目が分のzigzagで偶数です。今の形は`sheltersim-run-v7`です（#628、#629）。v6（#478）からの違いは、`llm_link`の行を足したことだけです。v6のRunは今も読め、そのまま続きを計算できます。続きを計算しても`llm_link`の行は足さず、v6のままです。v6のRunは口のつなぎ方を持たないので、分へ飛ぶときは、v7より前と同じく、テープのあるRunにだけ、呼ぶ側が伝える上限（伝えなければモデルの既定）で口をつなぎます。v6のRunから作った分岐の子はv7です。v6のv5（#368）からの違いは、判断の記録（旧ローカル版の`_IndexedMetricSink`の行。どこも読んでいませんでした）の部分とその数をなくしたことだけです。v5のv4（介入の子の分岐を足した形、#306）からの違いは、先頭のhashを圧縮前の中身から取ること、途中の点の前にいつも塊を閉じること、`run`の行のモデルの版・エンジンの版・縮め方、判断の記録・会話・LLMのテープの部分とその数、保存する前の機微な文字列の確かめ、子が親の部分を参照すること（[project-persistence.md](project-persistence.md#ブラウザーの介入と子の分岐306)）です。v1〜v5のRunは読まず、`stored_run_outdated`（計算し直してください）の誤りにします。ほかの形と別の版の点も誤りにします。Nodeのテスト`native/wasm/tests/node_saved_points.mjs`は、メモリーの置き場で、各点、点の間、最初の点の前、終わりの分へ飛んで、止めずに進めたRunと同じdigestになることを確かめます。100人・7日で計った大きさと時間は#251に記録しています。

ブラウザーでの時間とメモリは、試しの世界（Projectの画面の生成Scenario、1日、seed 2026、20人と100人）で計ります。`benchmarks/wasm_trial_worlds.py`が中核の作る0分の世界を書き出し、ネイティブの`PlainRun`のdigestと時間を記録します。`benchmarks/wasm_trial_measure.py`は、計測のページ（`benchmarks/wasm_trial/index.html`）をPlaywrightのChromiumとFirefoxで開き、WASMで同じ世界を進めます。Playwrightとそのbrowserはprojectの依存ではないので、計る環境に入れます。書き出しと結果は生成物なので、リポジトリーの外に置きます。

この節と下の静的サイトの道具（`wasm_trial_measure.py`、`static_site_check.py`、`static_site_e2e.py`）は、`--browsers webkit`でWebKitでも動きます（`python -m playwright install webkit`と、`python -m playwright install-deps webkit`が入れるOSのライブラリが要ります）。PlaywrightのWebKitは、使い捨てのcontext（`browser.new_context()`）ではOPFSを開けず、`navigator.storage.getDirectory()`が`UnknownError`になります（#253）。そのため道具は、WebKitだけ、contextごとに新しい空のディレクトリーをprofileにして開き（persistent context、`benchmarks/browser_profiles.py`）、閉じるときに消します。ChromiumとFirefoxは、これまでの計測と比べられるように、使い捨てのcontextのままです。

~~~shell
python benchmarks/wasm_trial_worlds.py --output wasm-trial
wasm-bindgen --target web --out-dir wasm-web native/target/wasm32-unknown-unknown/release/sheltersim_wasm.wasm
python benchmarks/wasm_trial_measure.py --worlds wasm-trial --pkg wasm-web --output wasm-trial/browser.json
python benchmarks/wasm_trial_measure.py --worlds wasm-trial --pkg wasm-web --store --output wasm-trial/store.json
~~~

`wasm_trial_worlds.py`の`--minutes`は、Scenarioの長さを変えます（既定は1日。7日なら`--minutes 10080`。世界の名前は`trial-100-7d`のようになります）。Projectの経路の計算（保存したRunへの計算）が要らなければ`--skip-project`で省きます。

`--store`は、計測のページの代わりに保存のページ（`benchmarks/wasm_trial/store.html`）を開きます。世界ごとに1回、WorkerのWASMで進めながらOPFSに残し、読み戻してdigestを確かめ、時間（tick、圧縮、書き込み、読み戻し）、WASMのメモリ、保存の大きさを書きます。途中の点は`--save-every`分ごとに残し（既定360）、点から一番遠い分へ飛ぶ時間（戻す、計算する）と、点の大きさと残す時間も書きます。`--chain`を付けると、各点に戻して次の点まで計算し、残した点と同じになるかも確かめます。

ブラウザーは、Project・Run・Branchの記録を、各Branchの保存したRunの隣に置き（`native/wasm/js/project_store.mjs`、#265）、Projectを1つのファイル（`sheltersim-project-bundle`の版1、拡張子`.shelterproj`）に書き出し、読み込みます。記録の形とファイルの形は[project-persistence.md](project-persistence.md#ブラウザーのproject記録と1つのファイル265)にあります。`native/wasm/tests/node_project_store.mjs`は、メモリーの置き場で、記録を作り、書き出して空の置き場に読み込むと答えとdigestが同じになること、壊れたファイルを断ることを確かめます。CIの`ブラウザー版の計算`のjobも動かします。

~~~shell
node native/wasm/tests/node_project_store.mjs wasm-pkg
~~~

Branchの指標の時系列（`GET …/history?kind=kpis`）、レポート（`GET …/report`）、LLMの状態（`GET …/llm-status`）には、同じRunにローカル版・VM版のserverが返すJSONと同じbytesで答えます（#266）。答えは中核の`sheltersim_core::answers`（`history`、`report`、`routes`）が書き、`native/wasm/js/api_answers.mjs`は要るファイルと保存した標本を読み、作ったレポートを残します（#449）。時系列は保存した指標の標本から作り（中核の`sheltersim_core::history`、WASMの`KpiHistory`）、#430より前のPythonの履歴の索引と同じ行、同じページ送り、同じ誤りにします。行には、標本の欄に加えて、直近24時間の平均トイレ待ち時間（`toilet_wait_mean_24h_minutes`、1440分前の標本との差。#448）を足します。小数は中核が書くので、JSで読み直しません。レポート（評価の規則のfallback）は、終わったBranchで最初に聞かれたときに、保存したRunの最後の分から作ります。欄の中身は[project-persistence.md](project-persistence.md#ブラウザーの時系列レポートllmの状態266)にあります。`native/wasm/tests/node_api_answers.mjs`は、`native/core/tests/data/api_answers.json`（`tests/support/core_api_answers.py`が、Projectの画面の経路で計算したRunとserverの答えから作ります）と同じRunをWASMで計算し、いくつもの`start`・`end`・`step`・`limit`とcursorのページ送り、別の問い合わせのcursor（#278）、誤りの答えが、serverの答えと同じsha256になることを確かめます。CIの`ブラウザー版の計算`のjobも動かします。2番目の引数に、同じ作り方の大きいRunのファイルを渡せます。

~~~shell
node native/wasm/tests/node_api_answers.mjs wasm-pkg
~~~

APIキーなしの介入の読み取り（画面の「この時刻から分岐を作る」の介入の文、#303）は、中核の`sheltersim_core::interpret`（`compile_offline`、WASMの`compileInterventionOffline`）が、APIキーなしの`CompilerResult`で答えます（規則の読み取り、節の網羅、6つの作用の検証、結果の文、usageのhash。#430より前はPythonのcompilerでした）。正規表現はPythonの書き方のまま、Pythonの`\w`・`\b`・`\d`・`\s`の意味で動かします（`native/core/src/interpret/text.rs`）。primitiveの説明とschema（`native/core/src/interpret/primitives.json`）は#430から中核のものです。10進の数字の表（`native/core/src/interpret/digits.rs`）は`python native/core/tools/interpret_tables.py`で書き直します。`native/wasm/tests/node_interpret.mjs`が、`native/core/tests/data/offline_interpreter.json`の文と要約の組で、#430より前に記録した答えと同じsha256になることを確かめます（`native/core/tests/interpret.rs`と同じ値です）。CIの`ブラウザー版の計算`のjobも動かします。

~~~shell
node native/wasm/tests/node_interpret.mjs wasm-pkg
~~~

計算済みの例をブラウザーの形で作るには、VMの例と同じ`scripts/build_project_sample.py`に`--bundles`を付けます（#427で1つの道具にまとめました）。VMの例と同じく、画面の道（ProjectAPI）で、3つの例（[demo-guide.md](demo-guide.md)の「計算済みの例」）ごとに、Scenarioを作って最後まで計算し、分岐の時刻に介入（分岐比較の画面が組み立てるのと同じ型付きのprogram）をプレビューし、適用し、子のBranchを最後まで計算します（#310）。ローカル版・VM版はブラウザーと同じ形（今はv6）で保存するので、各例のProjectを、ブラウザーが読み込む1つのファイル（`<Project>.shelterproj`、Rustの`ProjectFiles.export_project`）に書きます。子は親の保存したRunを、分岐の世界を戻した親の途中の点まで参照し、写しません（#368）。ファイルは生成物なので、リポジトリーの外に置きます。

~~~shell
SHELTERSIM_LLM_MODE=offline python scripts/build_project_sample.py sample-projects --bundles samples
~~~

ブラウザーでの書き出しと読み込みは、`benchmarks/wasm_trial/project.html`で確かめます。`--project`は、試しの世界ごとにOPFSのProjectへ計算し、書き出し、OPFSを消してから読み込み、digestとProjectの道の答えが同じかを確かめます。`--bundle`は、道具が作ったファイルを空のOPFSに読み込み、各Branchのdigestを確かめます。

~~~shell
python benchmarks/wasm_trial_measure.py --worlds wasm-trial --pkg wasm-web --project
python benchmarks/wasm_trial_measure.py --bundle samples/sample.shelterproj --pkg wasm-web
~~~

### ブラウザー版のAPI（#266）

ブラウザー版では、画面（`/`、`demo-v2*.js`）を変えずに、同じAPIにページの中で答えます（#263）。答えのJSONと誤りは、ローカル版・VM版と同じ中核の関数（`sheltersim_core::answers`。PyO3では`sheltersim_native.rules.answers`）が書きます（#449、表で「中核の答え」とした道）。JSは要求の振り分け、OPFSのファイルの読み書き、計算の順番を受け持ちます。ブラウザー版の`index.html`（serverの`demo-v2.html`に1行足したもの）は、画面のscriptより先に`native/wasm/js/api_fetch.js`を読みます。このscriptは`window.fetch`を包み、そのサイトの`/api/v1/...`への要求（画面の`api()`とPDFの`fetch`）を専用のWorker（`native/wasm/js/api_worker.mjs`）へ渡します。ほかの要求は元の`fetch`へ渡します。Workerは、サイト専用の保存（OPFSの`projects/`）とWASMから、Pythonのserverと同じstatusとJSON（誤りは`{"error", "code"}`）で答えます（`native/wasm/js/browser_api.mjs`）。要求と計算のひと区切り（下）は1つずつ順に行い、どれもWeb Lock（`sheltersim-browser-store`）の中で行うので、2つのタブが同じファイルを同時に開くことはありません。

| 道（`/api/v1/projects`から） | ブラウザー版の答え |
|---|---|
| `GET`（一覧）、`POST`（作る）、`GET {project}`、`GET runs`、`GET runs/{run}`、`GET runs/{run}/evidence` | OPFSの記録（#265）。`project_store.mjs`が記録のファイルを読み、中核の`sheltersim_core::answers`が答えを書きます（#449） |
| `GET …/branches/{branch}/timeline?minute=` | その分のframe（中核、#264）。`state_hash`は世界のdigest。確かめは中核の答え（#449） |
| `GET runs/{run}/replay-frames`（1つの分岐） | 1〜8分のframe（`state_hash`は`null`、#500）。確かめと答えの形は中核（#449） |
| `GET …/history?kind=kpis`、`report`、`llm-status` | 中核の答え（#449）。読むのは`native/wasm/js/api_answers.mjs`（上の段落）。`history`は`kpis`と範囲の要約の`summary`（#612）のほかの`kind`は「未対応」 |
| `POST runs/{run}/resume`、`POST runs/{run}/cancel` | Workerで計算する・止める（`native/wasm/js/compute.mjs`、#267、下） |
| `POST …/branches/{branch}/intervention-preview`、`intervention-apply` | APIキーのないVMと同じ介入のプレビューと、子の分岐を作る適用（#306）。確かめ、答え、下書き、`last_fork`は中核（#449）。`native/wasm/js/interventions.mjs`はファイルとRunを読みます。子を作る手順は中核の`Procedure.fork`です（#476）。`GET runs/{run}`は`last_fork`も返します |
| `GET runs/{run}/compare`、2つの分岐の`GET runs/{run}/replay-frames` | 比較（#307）。確かめ、分岐の受領の読み取り、差と答えの形は中核（`sheltersim_core::answers::frames`、#449）。`native/wasm/js/comparison.mjs`は分岐のjournalを読み、frameを作ります |
| `POST …/branches/{branch}/questions` | APIキーのないVMと同じ決まった答え（#308）。確かめ、答え、残すturnは中核（#449）。`native/wasm/js/questions.mjs`は記録・frameを読み、turnを残します |
| `POST runs/{run}/delete` | 中核の答え（#449）。serverと同じ確かめ（`confirmation`がRunのID、そのRunを計算していないこと、状態が`running`でないこと）の後、OPFSのRunのフォルダーを消し、持っているSimulationと時系列の表を手放します（#376） |
| `GET …/branches/{branch}/conversations` | 中核の答え（#449）。分岐の保存したRunの`conversations`の部分（`questions.mjs`が終わりの行の後に書く、#368）の最後の100件を古い順に。serverと同じく各turnに`schema_version`を付けます（#376） |
| `POST runs/{run}/pdf-report` | 中核の答え（#449）。serverの確かめの後、考察なしのレポート（#582）。考察を求めて合言葉がなければ、APIキーのないVMと同じ409 `pdf_analysis_offline`（#309、[project-persistence.md](project-persistence.md#ブラウザーのpdfレポート309)） |
| `scenario-*`、`/api/v1/projects`以外の道 | 409 `{"error": "ブラウザー版では未対応です（…）", "code": "browser_unsupported"}` |

分ごとのframeは、分岐ごとに1つ手元に置いたSimulationから作ります。後の分は、手元のSimulationを進めるほうが途中の点から戻すより安いとき（手元の分がその分以前の一番近い点以後か、差が360分以内）は進め、それ以外は`RunReader.seek`で途中の点に戻してから計算します（#251）。再生（`replay-frames`）は手元のSimulationを進めるだけで、戻しません。手元に置くSimulationは2つまでで、置き換えるものは先に解放します（WASMのメモリーは縮まないため）。digestは、Runが持つログのhashの途中の状態に増えた記録だけを足して求めます（上の段落）。

ページを開いただけでは、計算済みの例を取り寄せません（#411）。Workerは起動時に、サイトの例の一覧（`/sample/examples.json`。形は`browser_api.mjs`の`EXAMPLES_FORMAT`）だけを読みます。一覧の各項目（サイトを作ったときの`--bundle`の順。ホームもその順に出します）は、例の目録（`<Project>.json`。形は`SAMPLE_FORMAT`）の場所、Project、大きさ、sha256と、取り寄せる前に画面が出す中身（Runと分岐の数、最初のScenarioの自治体・災害・人数・分）です。ホームの「計算済みの例を取得する」が一覧を出し、選ばれた例だけを取り寄せます。取り寄せた例（`scripts/build_project_sample.py --bundle`の1つのファイルを分けたもの）は、各部分と全体のsha256を確かめてから読み込みます（`importProject`）。その間は、選ぶ画面に進み具合を出します。読み込んだ例のsha256は、Projectごとに`projects/`の隣（`site-sample.json`の`examples`。#411の前の形`{sha256, project_id}`も読みます）に残します。サイトが上げ直されて例が変わったとき、または一覧から消えたときは、起動時にその例のProjectを消し、ホームはもう一度取得できるようにします。例はサイトのもので、利用者のシナリオではないためです（#411の前も、例が変わると開いたときに置き換えていました）。ホームの一覧で例のRunをすべて削除したときも、その例は取り寄せていないものとして扱い、ホームはもう一度取得できるようにします。取り寄せ直すと、例のProjectに読み込み直します（`browser_api.mjs`の`exampleHeld`、#440）。`native/wasm/tests/node_browser_api.mjs`は、メモリーの置き場で、記録の答え、保存した点・その間・前に戻る分のtimeline、続く再生の窓のframeが止めずに進めたRunのframeと同じbytesになること（再生の窓では戻さないこと）、Pythonと同じ誤り、未対応の道、`api_answers.mjs`の道をつないだこと、例の部分の確かめと読み込み、例の一覧とsha256の記録の形を確かめます。CIの`ブラウザー版の計算`のjobも動かします。

~~~shell
node native/wasm/tests/node_browser_api.mjs wasm-pkg
~~~

#### ブラウザーで計算する（#267の段階B）

計算するRunは、Scenarioから作ります（`scenario_routes.mjs`の`POST runs`。シナリオの承認と同じく、WASMが0分の世界を作ります）。#411の前は、Workerが例を読み込んだ後に、例のRunと同じScenarioの計算していないRun（`run-browser-compute`）を作り、ホームの「このブラウザーで計算」に出していました。開発者が計算時間を見るためのものだったので、画面とWorkerから外しました。計算時間は`benchmarks/static_site_check.py --compute`で計ります（下の段落）。頁がブラウザーの「戻る」のcache（back-forward cache）から出たときは、読み直します。サイトを上げ直した後に古い頁が残らないようにするためです。画面では、Runを開き、ヘッダーの「計算する」（`#play`、#441）で最後まで計算します。計算中は同じボタンが「中止」になります。

| 道 | 答え |
|---|---|
| `POST runs/{run}/resume` `{branch_id, target_minute}` | Pythonの`submit`と同じ順に確かめ、同じ誤りで断ります（項目の過不足、計算中の分岐、ほかの計算がある（1つずつ）、ないBranch、計算済みの先から終わりまでにない分、ほかのタブが計算中の分岐は`run_worker_busy`）。受けると分岐とRunを`running`にし、`{"branch_id", "run_id", "status": "running", "target_minute"}`を返して、Workerで計算を始めます |
| `POST runs/{run}/cancel` `{}`または`{branch_id}` | そのRunの計算に止まるよう伝え、その時のRunの記録を返します（Pythonと同じく、まだ`running`のことがあります）。何も計算していないのにRunが`running`なら（ほかのタブの計算）、Pythonと同じ`run_worker_busy`で断ります |

計算の手順は中核の段取りの機械（`sheltersim_core::compute`の`Procedure`、WASMの`Procedure.goOn`、#476）で、ローカル版・VM版と同じです。JS（`run_store.mjs`の`StepHost`）は、機械が返す指示（記録・目録・部品を読む、部品を書く、行を足す、記録を書く、計算する）をOPFSで行うだけです。OPFSのsync access handleの`write`は、途中で失敗すると書けたbytesの数だけを返すことがあります。そのときは残りを書き直し、それ以上書けなければその書き込みで計算を`failed`にして、部品の場所も目録の行も、書けていないbytesの上に確定させません。記録は前の先頭のままなので、次の計算は書きかけの行を切り落として続けます（#637）。計算は、分岐の保存したRunを先頭（下）まで切り戻し、そこへ戻して（#251。0分は書き出した世界から）、`CHUNK_TICKS`（60）tickずつのひと区切りで進めます。別のモデル版で計算したRunは閲覧のみで、計算を始めずに409の`run_model_view_only`で断り、保存の間の分は計算し直さずに直前の点を表示します（D2。[project-persistence.md](project-persistence.md#ブラウザーで計算するbranchの先頭267)）。ひと区切りは要求と同じ列に並ぶので、Workerは区切りの間にtimeline、history、記録の要求に答えます。360分ごと（Runの`save_every`）、目標の分、止められた分では、ログと標本の塊を閉じ、LLMのテープの項目を書いてから途中の点を保存し、分岐の記録の`computed_until`と`checkpoint_hash`をそこへ進めます。その分のframeも作って残し、画面が続けて求めるその分のtimelineに使います。終わったら、時計の終わりなら`completed`（保存したRunは0分から計算したRunと同じく、最後の点、`world`、`end`の行で終わります）、目標の分か止めたときは`paused`、誤りなら`failed`を分岐とRunの記録に書きます。OPFSのファイルは区切りごとに開いて閉じます（1つのファイルを同時に開けるのは1つのsync access handleなので、区切りの間の読み取りが自分で開けるように）。計算中の分岐はWeb Lock（`sheltersim-compute/{project}/{run}/{branch}`）を持ち続けます。画面は、計算中は表示中の時刻を動かさず、最後まで計算するまでシミュレーションを薄くして待ちます（#482）。

初めて計算を始めるとき、ページは`navigator.storage.persist()`を1回だけ求めます（#265の決定。ページを開いただけでは求めません）。求めたことはlocalStorageに残し、断られても計算は続けます。`persist`はWorkerにはないので、`api_fetch.js`が`resume`の要求を見て呼びます。

計算の途中でページを閉じると、Workerも止まります。分岐の記録は最後に進めた先頭のままで、保存したRunにはその後の行（や、途中で切れた行）が残ることがあります。次に開いたとき、Workerは、`running`のままでWeb Lockを誰も持っていない分岐とRunを`interrupted`にします（Pythonのserverの起動時と同じ。記録が最後の分まで進んでいる分岐は`completed`、#673）。先頭の分までは読め、「計算」で先頭から続けられます。

`native/wasm/tests/node_compute.mjs`は、メモリーの置き場（OPFSと同じく、1つのファイルを同時に1つしか開けない）で、Pythonと同じ誤りとJSON、区切りの間の答えと先頭のframe、止める、ページを閉じた後の`interrupted`と続きを確かめ、こうして何回にも分けて計算したRunの世界・ログ・標本のdigestとframeと時系列が、止めずに計算した例のRunと同じになることを確かめます。CIの`ブラウザー版の計算`のjobも動かします。2つ目の引数に例のファイル（`build_project_sample.py --bundles`の1つ）を渡すと、その例（墨田区の例なら100人・7日）で同じことを確かめます。

~~~shell
node native/wasm/tests/node_compute.mjs wasm-pkg
node native/wasm/tests/node_compute.mjs wasm-pkg samples/sample-2.shelterproj
~~~

### ブラウザー版の静的サイト（#266）

ブラウザー版は、サーバーなしで動く静的サイトです。画面のファイル（`demo-v2*`）、ブラウザー版の`demo-v2.html`（serverのものに、上のscriptの1行を足したもの）、`native/wasm/js`のAPIのファイル、WASM（`--target web`）、計算済みの例を分けたものを、`scripts/build_static_site.py`が1つのディレクトリーに組み立てます。サイトは生成物なので、リポジトリーの外に作り、commitしません。外部の部品のライセンスの表示（下の表）を作るため、WASMを作ったのと同じ`cargo`・`rustc`が要ります。

~~~shell
cargo build --manifest-path native/Cargo.toml -p sheltersim_wasm --target wasm32-unknown-unknown --release
wasm-bindgen --target nodejs --out-dir wasm-pkg native/target/wasm32-unknown-unknown/release/sheltersim_wasm.wasm
wasm-bindgen --target web --out-dir wasm-web native/target/wasm32-unknown-unknown/release/sheltersim_wasm.wasm
SHELTERSIM_LLM_MODE=offline python scripts/build_project_sample.py sample-projects --bundles samples
python scripts/build_static_site.py ../hinanjo-if-site --pkg wasm-web --bundle samples/sample.shelterproj \
  --bundle samples/sample-2.shelterproj --bundle samples/sample-3.shelterproj --fetch-shelters
python scripts/serve_static_site.py ../hinanjo-if-site --port 8000
~~~

最後のcommandは、手元で確かめるためのserverです（127.0.0.1だけ）。`http://127.0.0.1:8000/`を開くと、画面のホームに、例のRun（最初の例なら`/?project=sample&run=run-minato-arrivals&branch=main#simulation`）が出ます（ブラウザー版では、「計算済みの例を取得する」で例を取り寄せた後）。標準ライブラリーの`http.server`は`/demo-v2`を`demo-v2.html`で答えないので、このscriptを使います。

サイトの中身：

| 道 | ファイル |
|---|---|
| `/` | `index.html`。`demo-v2.html`と同じ頁で、ホームを開きます。保存済みのシナリオ（取り寄せた例と自分のシナリオの1つの一覧、各行に「削除」、#440）、「計算済みの例を取得する」（#411）、ライセンスの表示へのリンク（#371） |
| `/demo-v2.css`、`/demo-v2*.js`、`/demo-v2-logo.jpg` | 画面のファイル（変えずに写す） |
| `/admin` | `admin.html`。中継の合言葉を発行・確認・停止する管理の頁（#433、下の「LLMの中継」）。画面からはリンクしません。道は`scripts/build_static_site.py`の`ADMIN_PAGE`だけが決めます |
| `/LICENSE.txt` | リポジトリーの`LICENSE`（MIT）。`.txt`の2つは先頭にUTF-8のBOMを付けます。Workersは`.txt`を文字コードの指定なしの`text/plain`で返すため、BOMがないとブラウザーが日本語を文字化けさせます（#410） |
| `/THIRD-PARTY-NOTICES.txt` | WASMに入る外部のcrateの一覧と、そのライセンス・表示のファイルの本文（#290）。`sheltersim_wasm`の通常の依存を`cargo tree`でたどり（wasm32のtarget、proc-macroとそれだけが使うものを除く）、各crateのpackageの`LICENSE*`・`COPYING*`・`NOTICE*`などを入れます。同じ本文は1回だけ書きます。そのようなファイルのないcrateがあると、サイトを作りません |
| `/THIRD-PARTY-NOTICES-rust-library.html` | WASMに入るRustの標準ライブラリーの表示（rustcの`share/doc/rust/COPYRIGHT-library.html`をそのまま写したもの） |
| `/browser/` | `api_fetch.js`、`api_worker.mjs`、それが読むmodule、`pkg/`（WASM）、`gsi-shelter-index.json`と`gsi-shelters/<自治体コード>.json`（下の段落） |
| `/sample/examples.json` | 例の一覧（#411）。ホームが「計算済みの例を取得する」で出します |
| `/sample/<Project>.json`、`/sample/<Project>.shelterproj.000`… | 例ごとの目録と、`--part-mib`（既定16 MiB）以下に分けた部分（例えば`sample.json`、`sample-2.json`）。選ばれたときだけ取り寄せます。例のProjectは`sample`か`sample-…`で（画面はこの名前のProjectを例として扱います）、サイトの道具はほかの名前の例と、同じProjectの例が2つあるのを断ります |
| `/version.json` | サイトを作ったcommitと、そのとき追跡しているファイルにcommitしていない変更があったか（`{"format": "sheltersim-site-version", "version": 1, "commit": "…", "modified": false}`、#563）。追跡していないファイル（作ったものなど）は数えません。gitの作業ツリーの外で作ると`commit`は`null`です。公開しているサイトがどのcommitかを、このファイルで確かめられます |
| ないファイルの道 | `404.html`（status 404） |

シナリオのプレビューの地域の調べ（`native/wasm/js/research.mjs`、#300）は、国土地理院の住所検索をブラウザーから問い合わせます（VMと同じ。CORSは`*`）。全国の指定避難所のCSV（約11.7 MB、CORSなし）は取り寄せず、サイトを作るときに読んだsha256、HTTPの情報、読めない行の数、自治体コードごとの名前（`providers.gsi_shelter_index`）を`/browser/gsi-shelter-index.json`に置き、自治体コードごとに照合できる行（宿泊の避難所の共通IDで施設名のある行。調べが読む列と、自治体名が空かどうかだけ。`providers.gsi_shelter_rows`）を`/browser/gsi-shelters/<自治体コード>.json`に置きます（#332）。索引は一度だけ読み、行は照合に要るとき（自治体コードの指定、名前がひとつの自治体コードに決まるとき）にそのコードの分だけ同じoriginから読みます。読めないとき、または索引と違うCSVの行のときは、PythonがCSVを取り寄せられないときと同じく、避難所一覧を「unavailable」にします。`--fetch-shelters`はCSVをその場で取り寄せ、`--shelter-csv PATH`は手元の写しを読みます。手元の写しの取得時刻は`--shelter-retrieved-at`で決められます（Pythonと比べる確かめで、Python側の止めた時計に合わせるため。地域の調べの時刻はScenarioに入ります）。どちらもないと索引も行も置かず、プレビューは「未対応」になります。このときサイトは`api_fetch.js`の行に`data-scenarios="unavailable"`を付け、画面は新しいシナリオの入力を出さずに理由を出します（#372）。e-Stat、地域のデータ、気象はVMと同じ「設定なし」です。`node native/wasm/tests/node_research.mjs wasm-pkg`が、`native/core/tests/data/research_cases.json`（`tests/support/core_research.py`：記録した住所検索の答え、合成の避難所CSVとその索引・行、止めた時計）でPythonの調べと同じbytesになることと、名前だけで答えられる照合では行を読まないことを確かめます。

シナリオの画面の道（`POST {project}/scenario-preview`、`scenario-approve`、`POST {project}/runs`）は、`native/wasm/js/scenario_routes.mjs`がAPIキーのないPythonのserverと同じに答えます（#301）。文の読み取り（`parseScenarioText`）、条件の入力の確かめ（`scenarioRequest`）、地域の調べ（`research.mjs`）、組み立て（`buildScenario`）、0分の世界（`initialEntry`）、Runの`model_versions`とevidence（`modelVersions`、`runEvidence`）を使います。プレビューはPythonと同じに下書き（`drafts/<preview>/`）と準備の記録（`preparation.json`）に残し、承認で保存したScenarioからRunとその`main`の0分を作ります（計算は`resume`）。`preview_id`・`draft_id`はuuid4です。使用量の台帳（`usage/`）は、offlineでは何も使わず画面も読まないので書きません。下書きと準備の記録は、Projectの書き出し（`.shelterproj`）に入れません。画面が送らない項目（図面、日付、気象の地域）は「未対応」です。避難所の選択とe-Statは、公開用の地域データを準備した場合に利用できます。`node native/wasm/tests/node_scenario_routes.mjs wasm-pkg`が、コーパス（#293）の全件で、答え・Scenario・FacilityDesign・調べ・Runの記録・0分の世界がPythonと同じことを確かめます。

公開するときは、ディレクトリーをそのまま、ドメインの最上位で配るhostに置きます。画面は`/demo-v2.css`などを最上位からの道で読み、`/?…`へ`history.replaceState`するので、`https://example.org/repo/`のような下の道では動きません。

- 今の公開先は、Cloudflare Workersの静的なファイルの配信（static assets）です。手順と設定は下の「ブラウザー版の公開」にあります。
- 拡張子のない道（`/admin`）を同じ名前の`.html`で答えるhost：Cloudflare Workersの静的なファイルの配信（`html_handling`が既定の`auto-trailing-slash`のとき）、Cloudflare Pages、GitHub Pages（独自ドメインか、`<user>.github.io`のサイト）、Netlifyは、拡張子のない道を同じ名前の`.html`で答えます。Pagesは`404.html`がないと、ないファイルの道にも最上位の`index.html`を返すので、サイトには`404.html`を置き、ないファイルは404にします（Workersでは`not_found_handling: "404-page"`で同じになります）。GitHub PagesがJekyllを通さないよう`.nojekyll`も置きます。
- ほかのserverでは、拡張子のない道を`.html`で答える設定が要ります。例えばnginxなら`try_files $uri $uri.html =404;`です。`.mjs`は`text/javascript`、`.wasm`は`application/wasm`で送ります。
- 1つのファイルは`--part-mib`以下か、それより小さく保ちます（道具は20 MiBを超えると止まります。Cloudflare Workersの静的なファイルの配信とCloudflare Pagesの上限は、1ファイル25 MiBです）。
- サーバーの機能（認証）はありません。LLMは、同じWorkerの中継（下の「LLMの中継」、#419）を通して使います。
- 例は、ホームで選んだときに、そのファイル全体を取り寄せてブラウザーのOPFSに保存します（大きさと時間は#266）。OPFSを使えないブラウザー（設定やprivateの窓によっては。PlaywrightのWebKitの使い捨てのcontextでは`navigator.storage.getDirectory()`が`UnknownError`になります）では、Workerが最初にOPFSを開いて失敗を見分け、APIは503の`browser_storage_unavailable`で、お知らせ欄は「このブラウザーでは、計算の結果を保存する場所（OPFS）を使えません。…通常のウインドウで開いてください。」と答えます（#393）。ほかの準備の失敗は`browser_unavailable`です。どちらのときも、画面は「URLのproject/run指定を確認」の文を付けません。

サイトが画面の道に正しく答えるかは、`benchmarks/static_site_check.py`で確かめます。サイトを上のserverで配り、PlaywrightのChromiumとFirefoxで、それぞれ空のOPFSから開きます。`/`のホームで「計算済みの例を取得する」から最初の例（東京都港区）を選んで読み込み、時刻の帯で分へ飛び、240×で数秒再生し、レポートの頁の時系列のグラフが出ること、ページの誤り・consoleの誤り・お知らせ欄の誤りがないことを確かめます。`--python-projects`に、`scripts/build_project_sample.py`で作ったProjectStore（例のmainと同じScenarioをPythonのProjectの経路で計算したもの。比べるのはProject `sample`）を渡すと、記録、保存した点とその間の分のtimeline、飛んだ後と続く再生の窓、いくつかの`step`とページ送りの時系列、report、llm-statusについて、ブラウザーの答えのJSONとPythonのserverの答え（同じプロセスの`ProjectAPI`）を、値の型まで比べます。違って当然の項目（置き場の大きさ、Branchの`checkpoint_hash`と時系列の`anchor_hash`・cursorの中のanchor）は除き、除いた項目と理由を結果に書きます。Runの記録とRunの一覧も、そのまま比べます。0分の`state_hash`も比べます。Scenarioから作った世界は、0分から乱数の名前（`rng_state`、`CounterRNG`の`algorithm`と`seed`）を持つので（#281）、PythonのProjectの経路の最初の保存と、ブラウザーが始める書き出した世界は同じです。PlaywrightとそのbrowserはProjectの依存ではないので、確かめる環境に入れます。計った時間は#266に記録しています。

`--compute pieces full`を付けると、ブラウザーで計算するRunも確かめます（#267）。どちらも空のOPFSから始め、例を取り寄せてから、例のScenarioのRun（`run-check-compute`）を`POST runs`で作ります。`pieces`は、「計算する」を押し、1日を過ぎたら「中止」で止め、「続きから計算する」で続け、3日を過ぎたらページを閉じ、開き直して`interrupted`と先頭の分を確かめ、最後まで続けます。`full`は7日を一度に計算して時間を計ります。計算中に計算済みの分が進み、最後まで計算するまで画面が薄いこと、計算したRunで分へ飛ぶ・再生する・時系列のグラフが出ること、1分・4321分・10080分のframeとKPIの時系列が例のRunとRunのID以外同じ（同じScenarioとseedから同じ世界になる）ことを確かめます。計った時間は#267に記録しています。

~~~shell
SHELTERSIM_LLM_MODE=offline python scripts/build_project_sample.py sample-projects
python benchmarks/static_site_check.py --site ../hinanjo-if-site --python-projects sample-projects --output site-check.json
python benchmarks/static_site_check.py --site ../hinanjo-if-site --compute pieces full --output compute-check.json
~~~

画面の操作を最初から最後まで通し、APIキーのないPythonのserverと比べるのは、`benchmarks/static_site_e2e.py`です（#311）。PlaywrightのChromiumとFirefoxで、それぞれ空のOPFSから、次の5つの段を人と同じように画面で行います。

1. シナリオ（scenario）：`/?project=e2e#scenario`で基本の項目（墨田区・地震・100人・7日）→プレビュー→承認（Run）、すべての項目の入力の1例→プレビュー→承認（2つ目のRun）。文からの読み取りはAPIがONのときの選択肢なので、使いません（#583）。続けて、1つ目のScenarioを別のIDで`POST runs`し、そのIDへ別のScenarioを`POST runs`します（409 `run_id_conflict`）。
2. 計算（compute）：1つ目のRunを画面で最後まで計算します。1つ目のbrowserは一度に、2つ目は1日で止め、続けて最後までです（`--modes`）。
3. 介入（intervention）：4日目14:00（5160分）で、作用・対象・量を選んで介入を組み立て（#584。職員の追加、トイレの追加、toilet_01の停止）、それぞれプレビューし、最後のtoilet_01の停止を適用して、子の分岐を最後まで計算します。文章での指示はAPIがONのときの選択肢なので、使いません。Python側は、画面が組み立てて適用したprogram（そのIDは固定した`crypto.randomUUID`の1つ）をそのまま使って分岐を作ります。組み立てるたびに画面のIDを1つ使うので、子の分岐のIDはその後ろになります。
4. 比較（compare）：画面の比較と、いくつかの分の`compare`、2つの分岐の再生の窓です。
5. 振り返り（report）：レポートの頁（report、evidence、llm-status、指標の時系列）、質問（合言葉がなければ質問の欄が使えないこと、経路はAPIキーのないVMと同じ409 `question_offline`。#585）、分析レポート（APIがOFFなので考察なしの印刷用ページ。#582）です。

各段で、ブラウザーの答え（画面の要求は`fetch`を包んで捕まえ、確かめの要求はページから送ります）を、同じ操作へのPythonのserverの答え（同じプロセスの`ProjectAPI`、`--work`の下の自分のProjectStore、`server.py`と同じ直列化）と、値の型まで比べます。Python側は同じ操作を同じ順に一度だけ行い、その答えを2つのbrowserで使います。比べられるように固定するもの：画面の`crypto.randomUUID`（RunとBranch、組み立てた介入のprogramのID）、地域の調べの時刻（Pythonの`datetime.now`と、ブラウザーのAPIのWorkerの`Date`）、国土地理院の住所検索（両方ともシナリオのコーパス`tests/support/scenario_corpus.py`の記録した答え）。避難所のCSVは、Pythonの調べとサイトの索引・行（`/browser/gsi-shelter-index.json`、`/browser/gsi-shelters/`）に同じファイルを使います。既定はコーパスの合成のもので、`--write-corpus-csv PATH`で書き出し、`scripts/build_static_site.py --shelter-csv PATH`でサイトを作ります（別のファイルなら道具にも`--shelter-csv`で渡します）。索引の取得の時刻とHTTPの情報（`retrieved_at`、`etag`、`last_modified`）はサイトを作ったときのものなので、道具はPythonの調べの値に差し替えて配ります。違って当然の項目（previewとdraftのID、`checkpoint_hash`、質問の`context_id`の乱数の部分、`static_site_check.py`の除く項目）と理由は、結果に書きます。

ブラウザーが`browser_unsupported`（409）で答える段は「まだない（not_available）」として止め、それを要る段を飛ばします。1の段がまだないときは、2〜5の段をサイトの例で行います（`--python-projects`に`scripts/build_project_sample.py`のProjectStoreを渡します）。比べて違う所があれば終了コードは1です。`--require-all`を付けると、すべての段がすべてのbrowserで通ったときだけ0です。`--work`はPython側の置き場で、Pythonのコード、native拡張、操作の入力と確かめる道（`PYTHON_SIDE_VERSION`を含む）が同じ間は答えを使い回します（`--fresh`でやり直します）。`--url`は公開したサイトを画面だけで確かめます（Pythonと比べず、固定もしません）。

~~~shell
systemd-run --user --scope -q -p MemoryMax=8G -p MemorySwapMax=0 \
  python benchmarks/static_site_e2e.py --site ../hinanjo-if-site --work e2e-work \
  --python-projects sample-projects --output e2e.json --screenshots e2e-shots
python benchmarks/static_site_e2e.py --url https://hinanjo-if.water7.workers.dev --output e2e-url.json
~~~

### ブラウザー版の公開（#289）

ブラウザー版は、Cloudflare Workersの静的なファイルの配信（static assets）に`wrangler deploy`で置きます（`https://hinanjo-if.water7.workers.dev/`、#286）。ふだんはGitHub Actionsから公開します（下の「GitHub Actionsで公開する」）。Pagesは使いません（wrangler 4.161では、`wrangler pages project create`も、新しい静的なサイトをWorkersに作ります）。設定は`deploy/workers/wrangler.jsonc`です。

| 項目 | 値 | 理由 |
|---|---|---|
| `name` | `hinanjo-if` | Workerの名前。URLは`https://<name>.<アカウントのsubdomain>.workers.dev/`です |
| `compatibility_date` | `2026-11-10` | 最初に公開した日。変えたときは、下の公開の後の確かめをやり直します |
| `main` | `relay.mjs` | LLMの中継（#419、下の「LLMの中継」）。`/llm/*`だけに答えます |
| `assets.directory` | なし | サイトはリポジトリーの外に作るので、`--assets`で毎回渡します。渡さないとwranglerが止まります |
| `assets.html_handling` | `auto-trailing-slash` | `/admin`を`admin.html`で答えます（`scripts/serve_static_site.py`と同じ）。`/admin.html`は`/admin`へ307で送ります |
| `assets.not_found_handling` | `404-page` | ないファイルの道に、サイトの`404.html`をstatus 404で答えます |
| `assets.binding` | `ASSETS` | scriptが`/llm/`以外の道をファイルの配信へ渡すための名前です |
| `assets.run_worker_first` | `["/llm/*"]` | scriptが先に答えるのは`/llm/*`だけです。ほかの道は、これまでどおりファイルの配信が答えます |
| `durable_objects`、`migrations` | `LEDGER`→`LlmLedger`、`v1`で`new_sqlite_classes` | 中継の1日の費用と合言葉の誤りを数える、サイトに1つのDurable Object（SQLite）です |

アカウントのID、APIトークン、`.wrangler/`（wranglerの手元の作業場所。`.gitignore`に入れています）はcommitしません。サイトは`_headers`・`_redirects`・`.assetsignore`を置かないので、配り方は上の表だけで決まります。`tests/integration/test_static_site.py`が、設定と作ったサイトがこの表のとおりであることを確かめます。

#### LLMの中継（#419）

ブラウザー版でLLMを使う機能のため、同じWorkerのscript（`deploy/workers/relay.mjs`）が`/llm/*`に答えます（決めたことは#287）。AnthropicのAPIキーは中継だけが持ち、画面には渡しません。使えるのは、こちらが配った合言葉を入れた人だけです。公開デモの間は、`/admin`で公開モードを ON にすると、合言葉なしで誰でも使えます（#601）。サイト全体の費用は、日本時間の1日で$50までで、公開モードの分は$40までです。道、合言葉の形、費用の数え方は`relay.mjs`の冒頭と`docs/llm-integration.md`の「ブラウザー版の中継」に書きます。作業（プロンプト）は`deploy/workers/relay_tasks.mjs`に置きます。いまある作業は、シナリオ作成の文を読む`scenario_text`（#421）と、中核の作業（結果への質問、介入の文章の読み取りとその修正、PDFレポートの考察。#470）です。中核の作業は、中核が書き出した作業目録`native/core/src/answers/relay_tasks.json`と照らして受けます。中核の作業を変えて目録が古くなると`cargo test -p sheltersim_core`が失敗するので、`SHELTERSIM_WRITE_RELAY_TASKS=1 cargo test -p sheltersim_core --test core llm_answers::`で書き直します。作業の中身はPythonから書いた`native/core/src/scenario/scenario_text_task.json`を読みます（`SHELTERSIM_LLM_MODE=offline python native/core/tools/scenario_text_task.py`で書き直します）。ホームで「API を有効にする」を済ませた画面は、「文章から条件を読み取る（AI）」に文があるとき、シナリオのプレビューの要求に合言葉を添え（`api_fetch.js`）、WorkerがこのWorkerの中継に文を送って、答えを中核で読みます。中継が答えないときは、理由を示してプレビューを失敗にします（#583）。`node native/wasm/tests/node_scenario_llm.mjs wasm-pkg`が、中継を差し替えて確かめます（CIの`ブラウザー版の計算`のjobも動かします）。

ブラウザーに保存した準備段階のAI利用記録は、プレビューをやり直すときや承認したRunへひも付けるときも、小数の費用を保持します。上記のテストは、模擬応答を使って記録の追記と承認後の値を確認します。

中継が使うsecretは、Workerのsecretです（GitHubのsecretではありません。`wrangler deploy`は前のsecretを残すので、1回入れれば公開し直しても消えません）。Cloudflareのアカウントに入れる人が、手元から入れます。

| secret | 中身 |
|---|---|
| `ANTHROPIC_API_KEY` | AnthropicのAPIキー。ないと、中継は合言葉の確認だけに答え、作業は503の`llm_relay_unconfigured`で断ります |
| `LLM_ADMIN_KEY` | 管理の頁（`/admin`）で使う管理用の鍵。ないと、管理の道は503の`llm_admin_unconfigured`で断ります |
| `LLM_PASSPHRASES` | （なくてもよい）コマンドで配る相手の一覧。`[{"label": "審査員A", "sha256": "…"}]`の形のJSONで、`sha256`は合言葉のSHA-256です。合言葉そのものは置きません |

最初に一度だけ、APIキーと管理用の鍵を入れます。

~~~shell
npx wrangler@4.161.0 login
npx wrangler@4.161.0 secret put ANTHROPIC_API_KEY --config deploy/workers/wrangler.jsonc   # 聞かれたらキーを貼る
node deploy/workers/new_passphrase.mjs --admin-key                                          # 管理用の鍵を作って出す（どこにも残さない）
npx wrangler@4.161.0 secret put LLM_ADMIN_KEY --config deploy/workers/wrangler.jsonc       # 聞かれたら上の鍵を貼る
~~~

それからは、サイトの`/admin`（#433）で合言葉を扱います。頁で管理用の鍵を入れて「鍵を確かめる」を押すと、中継が鍵を受け付けたときだけ、発行の欄と、相手ごとの今日と累計の回数・費用の一覧が出ます（鍵を入れる前と、鍵が違うときは出しません）。「合言葉を発行する」に相手の名前を入れると、中継が合言葉を作って一度だけ表示します（中継はSHA-256だけをDurable Objectの`recipients`の表に残します）。「停止」を押すと、その合言葉は次の要求から断られます。止めた名前で発行し直すこともできます。「公開モード」の欄のボタンで、合言葉なしで使える公開モードを ON / OFF にします（公開デモの始めに ON、終わったら OFF）。ON の間の使用量は、一覧に相手「公開」として出ます。管理用の鍵は頁を開いている間だけ使い、どこにも保存しません。管理の道（`POST /llm/v1/admin/recipients`、`issue`、`revoke`、`open`）の形は`relay.mjs`の冒頭にあります。

コマンドで配ることもできます（前からの道。secretの一覧は`/admin`からは止められません）。

~~~shell
node deploy/workers/new_passphrase.mjs 審査員A   # 合言葉と、一覧に足す1行を出す（相手ごとに1回）
npx wrangler@4.161.0 secret put LLM_PASSPHRASES --config deploy/workers/wrangler.jsonc     # 聞かれたら一覧のJSONを貼る
~~~

- 合言葉と管理用の鍵は相手（や自分）に直接渡し、リポジトリーやIssueに書きません。`new_passphrase.mjs`と`/admin`はどれもどこにも残しません。
- `/admin`で発行した相手は`/admin`の「停止」で、secretの一覧の相手は一覧からその行を消して`LLM_PASSPHRASES`を入れ直して止めます。
- 管理用の鍵が漏れたと思ったら、`LLM_ADMIN_KEY`を入れ直します。前の鍵はすぐに使えなくなります。
- 1つのアドレスから合言葉を10回間違えると、15分は受け付けません。管理用の鍵の誤りも、合言葉とは別に同じように数えます。
- 相手ごとの使った量は、中継のDurable Objectの`usage`の表に残り、呼ぶたびに`wrangler tail`とWorkersのログへ1行（相手の名前、作業、結果、費用）を出します。合言葉、APIキー、送った文は出しません。
- 公開のworkflowは、公開の後に`POST /llm/v1/session`が合言葉なしで401の`application/json`を返すこと、管理の頁（サイトを作った要約の`admin_page`）が200の`text/html`で、`POST /llm/v1/admin/recipients`が鍵なしで401（`LLM_ADMIN_KEY`を入れる前は503）の`application/json`を返すことを確かめます。本物のAPIは呼びません。
- `tests/unit/llm/test_relay.py`が、nodeで中継を動かして確かめます（Durable Objectは`node:sqlite`、Anthropicは決めた答えに差し替え。`tests/support/llm_relay_harness.mjs`）。

#### GitHub Actionsで公開する

公開は、GitHub Actionsのworkflow「ブラウザー版の公開」（`.github/workflows/deploy-browser.yml`）で行います。リポジトリーに書き込める人なら、Cloudflareのアカウントや手元のRust・wasm-bindgenがなくても公開できます。ActionsのタブでRun workflowを押すか、次のcommandで起動します。

~~~shell
gh workflow run deploy-browser.yml --ref main                    # 公開する
gh workflow run deploy-browser.yml --ref <branch> -f dry_run=true  # 作って確かめるだけ
~~~

workflowは、上の「ブラウザー版の静的サイト」と同じ手順でサイトを作ります。PythonのkernelとWASMは別のjobで並べて作り、例のRunとサイトの組み立てのjobに渡します（#415。Pythonのkernelはprofile `ci`、WASMは`--release`、wasm-bindgenはCIの`ブラウザー版の計算`のjobと同じ版とsha256、避難所の索引は`--fetch-shelters`）。サイトの`/version.json`がこのcommitで、追跡しているファイルに変更がないことを確かめてから、`wrangler deploy --dry-run`で設定とファイルを確かめ、Cloudflareへ送ります。送るときは、Workerの版にcommitのhashを`--tag`（先頭12桁）と`--message`で残します。

公開する回（`dry_run`でない回）は、サイトを作って送るjobがGitHubの環境`browser`を名乗るので、GitHubがその回をDeploymentとして記録します（#563）。リポジトリーのトップの「Deployments」に、今公開しているcommit、時刻、workflowの実行、サイトのURLが出ます。`dry_run`の回は環境を名乗らず、記録しません。環境`browser`は最初の公開で自動で作られます（保護の規則は付けていません）。今の公開は、次のどちらでも確かめられます。

~~~shell
gh api 'repos/{owner}/{repo}/deployments?environment=browser&per_page=1' --jq '.[0] | {sha, created_at}'
curl -s https://hinanjo-if.water7.workers.dev/version.json
~~~

Deploymentは公開のjobの始めに作られ、そのjobが失敗するとfailureの記録になります（`gh api 'repos/{owner}/{repo}/deployments/<id>/statuses'`）。成功した最後のDeploymentと`/version.json`の`commit`が、今の公開です。

- 公開するのは`main`だけです。ほかのbranchで公開を選ぶと、何も作らずに止まります。`dry_run`はどのbranchでも使え、Cloudflareには何も送らず、secretも読みません。
- 同時に動く公開は1つだけです。後から起動したものは、前のものが終わるのを待ちます。
- 公開の後に、次の2つを確かめます。どちらかが通らないと、workflowは失敗します。
  1. 道ごとの答え：`/browser/gsi-shelter-index.json`（サイトを作った時刻を持ちます）が今回作ったものになるまで待ち（最大5分）、`/version.json`がこの実行のcommitを答えるまで待ち（最大5分。#563の最初の公開では、索引が新しくなった後も、`/version.json`が一度404を返しました）、それが200の`application/json`であること、`/`が200の`text/html`、ないファイル（`/nope`）が404の`text/html`、`/browser/api_worker.mjs`が`text/javascript`、`/browser/pkg/sheltersim_wasm_bg.wasm`が`application/wasm`、`/sample/sample.json`と自治体コードごとの避難所の行（`/browser/gsi-shelters/`の最初のファイル）が`application/json`であること。
  2. 画面：公開したURLを`benchmarks/static_site_e2e.py --url`で、PlaywrightのChromiumとFirefoxで、それぞれ空のOPFSから開いて、すべての段を画面で通すこと（Pythonとは比べません）。ブラウザーごとに別のjobで同時に確かめます。Chromiumは一度に最後まで計算し（`--modes full`）、Firefoxは途中で止めて続けます（`--modes pieces`）。確かめるブラウザーからは、AIの中継（`/llm/*`）に要求を送りません。中継への要求には、公開モードがOFFのときの中継と同じ答え（401 `llm_open_closed`）を返します（`close_relay`）。そのため、公開モード（#601）がONのサイトでも画面はAPIなしの状態で確かめ、質問も409 `question_offline`になり、APIの費用はかかりません。以前は、公開モードがONの間に公開すると、確かめの質問が中継に届いて費用がかかり、「APIがOFFなのに質問できる」として失敗していました。
- サイトを作った要約（`site-build.json`）はrunのartifact `deploy-browser-site`に、画面の確かめの結果（`e2e-url.json`、画面の写し）は`deploy-browser-screen-chromium`と`deploy-browser-screen-firefox`に、30日残します。
- 公開した版を戻すときは、Cloudflareのdashboardか`wrangler rollback`で前の版に戻すか、戻したいcommitを`main`に入れて公開し直します。

workflowが使うsecret（リポジトリーのSettings → Secrets and variables → Actions。登録はCloudflareのアカウントを持つ人が行います）：

| secret | 中身 |
|---|---|
| `CLOUDFLARE_API_TOKEN` | Cloudflareのdashboardの「My Profile → API Tokens」で、テンプレート「Edit Cloudflare Workers」から作り、Account Resourcesを公開に使うアカウントだけに絞ったトークン |
| `CLOUDFLARE_ACCOUNT_ID` | 公開に使うアカウントのID（dashboardのWorkers & Pagesの画面にあります） |

#### 手元から公開する

secretのトークンが使えないときなど、Cloudflareのアカウントに入れる人は、手元からも公開できます。上の手順でサイトを作り（`../hinanjo-if-site`）、手元のserverで`benchmarks/static_site_check.py`と`benchmarks/static_site_e2e.py`を通してから、`npx wrangler@4.161.0 login`でアカウントに入り、`--dry-run`で確かめてから送ります。wranglerは、前の版と中身が同じファイルを送り直しません。公開の後は、上の2つの確かめを同じように行います。

~~~shell
npx wrangler@4.161.0 deploy --config deploy/workers/wrangler.jsonc --assets ../hinanjo-if-site --dry-run
npx wrangler@4.161.0 deploy --config deploy/workers/wrangler.jsonc --assets ../hinanjo-if-site
URL=https://hinanjo-if.water7.workers.dev
for path in / /admin /nope /browser/api_worker.mjs \
    /browser/pkg/sheltersim_wasm_bg.wasm /sample/sample.json; do
  curl -s -o /dev/null -w "$path %{http_code} %{content_type} %{redirect_url}\n" "$URL$path"
done
python benchmarks/static_site_e2e.py --url "$URL" --output e2e-url.json --screenshots e2e-url-shots
~~~

## 設定

packageは環境変数から設定を読み込み、.envを自動読込しません。.env.exampleは変数名と安全な例の一覧です。実keyはshellのsecret managerまたはローカル環境に置き、commitしないでください。

testではoffline modeを明示します。

~~~shell
export SHELTERSIM_LLM_MODE=offline
~~~

意図してAPIを使う場合だけANTHROPIC_API_KEYとSHELTERSIM_LLM_MODE=autoを設定します。routerは設定されたrequest数、同時実行数、token数、費用上限を適用します。live Providerの前にllm-integration.mdを確認してください。

## よく使うcommand

~~~shell
sheltersim --help
sheltersim model-catalog --scenario fixtures/scenarios/h00_small_replay.json
sheltersim prepare --scenario fixtures/scenarios/h00_small_replay.json --freeze --output /tmp/approved.json
sheltersim run --offline --scenario /tmp/approved.json --project-id study --run-id first
sheltersim inspect --project-id study --run-id first --kpis --limit 10
sheltersim compare --help
sheltersim project --help
~~~

Project CLIでは、Project作成、確認済みScenario保存、Run作成、Branch再開・分岐、履歴検索、利用記録確認ができます。Project dataは既定でruns/.projectsに保存します。CLIの--rootで別のローカルdirectoryを指定できます。

## ローカルWebアプリ

画面（`/`）の起動方法はdemo-guide.mdを参照してください。serverは既定で127.0.0.1にbindします。dataは`--runs-dir`の下の`.projects`にローカル保存します。認証がないため、hostedな複数利用者向けサービスではありません。

## packageと任意依存

pyproject.tomlでcoreと開発依存を固定しています。Anthropic SDKは任意依存です（`llm`）。施設図面の取り込み（任意依存`plan-import`）は#376でなくしました。

## ブラウザー版に地域の公開データを加える

公開サイトのビルド時に `scripts/build_static_site.py --region-data <設定JSON>` を指定します。
`--fetch-shelters` または `--shelter-csv` と組み合わせます。設定を省略したビルドは従来の
国土地理院の避難所一覧を使います。指定避難所の候補を選んだときも、実際の開設・受入状況の
確認は施設管理者が行います。

設定JSONの `regions` に、国土地理院の共通IDと同じ五桁の自治体コードをキーとして、
`name`（都道府県名を含む公式名）と次の項目を指定します。入力ファイルの相対パスは
設定JSONを置いたディレクトリから解決します。各 `source` に `id`、`title`、`publisher`、
公開資料の `url`、`edition`（調査年・版・想定条件など）、`license_note` を記録します。
利用する資料と再配布条件はビルド担当者が確認します。

| 項目 | 入力 |
| --- | --- |
| `population` | e-Statの `axis`（`age` または `household`）、`table_id`、`area_code`、`period_code`、年齢などの `dimension`、固定する分類の `categories`。公開用の設定は `check` に単位・分類・基準値を指定し、両方の表で同じ自治体の `observations_file` を参照します。既存のローカル設定は `EStatProvider.fetch_table` 形式の行配列も読み込めます。 |
| `municipal` | 自治体のCSVと、施設ID・名称・位置・指定区分等の `columns` 対応表。自治体標準オープンデータセット形式も、配布元の列名に合わせて指定します。共通IDがある行は `gsi_id` で照合し、独自IDの行は `designation` が `shelter_values` に一致する場合だけ追加します。面積は確認済みの延床面積（㎡）、備蓄は飲用水（mL）・食料（食）です。単位を変換する場合は事前に行います。 |
| `hazards` | WGS84のGeoJSON Polygon/MultiPolygonと、区分値の `category_field`（コードを表示用区分へ変換する場合は `categories`）。 `kind` は `flood`、`inland_flood`、`tsunami`、`storm_surge`、`landslide`、`earthquake`。想定の異なる資料は別の出典IDにします。災害区域を照合できない場合や、区域と交差しなかった場合も、施設の安全性は判定しません。 |
| `elevation` | GSI標高APIで施設地点を照会します。必要に応じて施設IDをキーとし、`latitude`、`longitude`、`elevation`、任意の `hsrc` を持つ取得済みJSONを `observations_file` に指定します。施設の床高には変換しません。 |

CSVとGeoJSONにはローカルの `file` または公開データの直接URL `download_url` を指定します。
ZIP、Shape形式、平面直角座標系の原本は事前に展開・変換してください。事前変換する場合も
原典のURL・版を記録します。自治体・ハザード・標高の資料は既存どおり取得・検証します。人口統計の更新はサイトのビルド前に行います。
検証した資料のハッシュと地域スナップショットの版を、承認されたシナリオの根拠情報に残します。

公開ブラウザー版は配信済みのGSI索引で自治体を照合し、プレビューのたびに住所検索APIを呼びません。
ブラウザーは自治体コードを確定できたときに、地域情報と入力災害に対応するハザードのJSONを
同時に取得します。台風では洪水・内水・高潮・土砂災害のうち配布されているファイルを読みます。
再プレビューは同じWorker内の取得結果を再利用します。データが用意されていない自治体や、
取得できない資料は既存の警告とともに表示します。公開値の設備・備蓄は実在施設を選んだ場合だけ
使用し、入力済みの面積・車いす対応トイレ数・在庫を優先します。備蓄は水・食料の両方を
確認できる場合に使用します。ハザードと標高は参照情報で、必要な停止条件は運営者が設定します。

回帰確認には `tests/unit/region/test_open_data.py` と、
`node native/wasm/tests/node_scenario_routes.mjs wasm-pkg` を使います。Nodeのテストは
通信を模擬したプレビューの初回・再表示時間と読み込み回数も出力します。公開サイトの利用者向け
通信時間を評価するときは、同一条件でブラウザーのNetwork計測と合わせて比較します。

### 国勢調査の配信と更新

公開ビルドは `--region-data deploy/region-data/regional.json` を使い、そこから
`census-2020.json` にある
墨田区（`13107`）と横浜市（`14100`）の検証済み人口統計を読み込みます。横浜市は市全体です。
区の入力に市全体の統計は適用しません。標高やハザードを照合する構成では、同じ自治体の
`population` にこの設定を組み込み、観測ファイルへの相対パスをその設定ファイルに合わせます。
ブラウザーは同一オリジンの索引と対象自治体のJSONを読み、取得・検証に使うe-Stat APIは呼びません。
出典記録には表ID・政府統計コード・調査年月・取得日時・適用範囲・分類・内容のSHA-256を含めます。
画面の出典欄にe-Statの表へのリンクと避難所IF！による加工を明記します。[e-Stat 利用規約](https://www.e-stat.go.jp/terms-of-use)

| 用途 | 令和2年国勢調査 人口等基本集計（政府統計コード `00200521`、2020年10月） |
| --- | --- |
| 年齢 | [表2-3-1（0003445097）](https://www.e-stat.go.jp/dbview?sid=0003445097)。`tab=2020_01` 人口、`cat01=0` 国籍総数、`cat02=0` 男女総数、`cat03` 年齢、単位は人。0～99歳は5歳階級。100歳以上は公式の再掲値 `R6` を1区分として使い、生成時の上限は120歳。互いに重なる再掲値と100歳以上の細分類は取得対象から外します。総数との照合には年齢不詳を含め、抽選の分母からは除きます。 |
| 世帯 | [表6-3-1（0003445278）](https://www.e-stat.go.jp/dbview?sid=0003445278)。`tab=2020_16` 一般世帯数、`cat01` 世帯人員区分、単位は世帯。総数は照合に使い、1～9人と10人以上の件数で世帯サイズを抽選します。10人以上は生成上10人とします。 |

時点コードは `2020000000`。区分コード・ラベル・単位・地域・時点・件数を検証し、抑制記号や
欠測をゼロとして補いません。墨田区の110歳以上には `-` があったため、両自治体で公式の
100歳以上の再掲値を採用しました。照合した値は次のとおりです。

| 自治体 | 人口総数 | 0～4歳 | 15歳未満（3階級の和と再掲値） | 年齢不詳 | 一般世帯総数 | 1人世帯 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 墨田区 | 272,085 | 10,445 | 28,028 | 319 | 145,609 | 75,960 |
| 横浜市 | 3,777,491 | 134,675 | 441,810 | 98,789 | 1,744,208 | 699,171 |

人口総数は[表1-1-1（0003445078）](https://www.e-stat.go.jp/dbview?sid=0003445078)、
一般世帯の総数・1～6人・7人以上（7～9人と10人以上の和）は
[表10（0003445080）](https://www.e-stat.go.jp/dbview?sid=0003445080)の家族類型総数と
両自治体で一致しました。年齢・世帯ともに採用区分の合計を公表総数と照合します。
合成した避難者には自治体の分布を抽選の重みとして使い、既存の世帯テンプレートによる年齢・人数の
制約を適用します。自治体全体の比率が単一避難所の生成結果にそのまま現れるとは限りません。
Pythonでの観測値から重みへの変換と静的データは同じ関数を使います。Pythonの任意表の手動照会と
公開版の検証済み2表では取得条件が異なります。既定モデルの人口生成は同じシードと重みで比較でき、
個別の設定や取得日時を含むScenario全体の一致は保証しません。

取得可能な環境で `ESTAT_APP_ID` を環境変数に設定し、次を実行します。Actionsの
「e-Stat 疎通確認」は指定featureブランチで検証ファイルを更新した場合に実行され、確認済みの
`<自治体コード>.json` を `estat-population` 成果物として出力します。Secretは取得ステップだけに渡します。
通常のCIとサイトビルドは収録済みのJSONを使います。本番配信の入口は引き続き `main` です。

```bash
# e-Statから、表ごとに自治体をまとめて取得
python scripts/update_estat_population.py deploy/region-data/census-2020.json

# Actionsの成果物や別のPCで作成したJSONを展開して取り込む
python scripts/update_estat_population.py deploy/region-data/census-2020.json --import-dir PATH
```

両方の表を検証できた自治体だけ、そのファイルを原子的に更新します。失敗した自治体の前回分は再利用
されます。ビルド時に有効な前回分がない場合は、その自治体の年齢・世帯人数に合成人口の既定値を
使い、避難所などの資料は通常どおり処理します。表や調査年を変更するときは、照合値と両表の
観測ファイルを同じ変更で更新してください。

#### featureブランチでの確認

WASMのWeb用パッケージと例の `.shelterproj` を用意し、次のようにローカルで配信できます。
`SITE_DIR` はリポジトリの外に置きます。 `/?project=census-check#scenario` で
「東京都墨田区」、比較用に「神奈川県横浜市」または配信対象外の「東京都港区」を入力します。

```bash
python scripts/build_static_site.py "$SITE_DIR" --pkg "$WASM_WEB" --bundle "$SAMPLE_BUNDLE" \
  --fetch-shelters --region-data deploy/region-data/regional.json
python scripts/serve_static_site.py "$SITE_DIR" --port 3000
```

[Actionsでの実測](https://github.com/mizukidayo1025/HinanjoIF-Shelter_Sim-/actions/runs/50294156688)。
すべてHTTP 200・`application/json`。`getStatsList` はキーなしでSTATUS 100・0件・1.035秒、
キーありでSTATUS 0・1件・1.843秒。絞り込み後の `getStatsData` は年齢46件・0.531秒、
世帯22件・0.987秒で、両方STATUS 0でした。Cloudの直接照会はキーなし・ありの順に
HTTP 200・`text/html`・`Request Rejected`、1.49秒・1.16秒、Support ID
`9226194283507358645`・`9226194283536421985` でした。

### 施設地点の公式資料と運営条件

`deploy/region-data/regional.json` が公開ブラウザー用の構成です。国土数値情報の
図形から作成した地点観測とGSIの標高を `deploy/region-data/geography/` に収録しています。
ビルドでは、住所・座標を持つGSIの指定避難所CSVを自治体別に分け、収録した地点観測を
施設IDと現在の座標の両方で照合します。移設・座標更新があった施設は以前の値を適用せず、
未確認として表示します。データのURL、版、指標、想定条件、原本と変換結果のSHA-256は
出典として保存します。選択施設を解除すると、自治体の人口統計は適用できますが、
個別施設の標高・ハザード・設備・在庫はシナリオから外れます。

| 系統 | 収録資料と確認例 |
| --- | --- |
| 避難所 | 国土地理院の公式CSV `mergeFromCity_1.csv`（2026-12-18取得）。墨田区39件、逗子市25件。 |
| 緊急避難場所 | 国土地理院の公式CSV `mergeFromCity_2.csv`（2026-12-18取得）。逗子市80件。施設名・住所・座標と同一住所フラグで照合できた重複を「兼ねる」と表示します。照合できなかった緊急避難場所は一覧で参照でき、宿泊施設の選択欄には追加しません。 |
| 河川洪水 | [A31 第4.0版 2022年度・一次メッシュ5339](https://nlftp.mlit.go.jp/ksj/gml/datalist/KsjTmplt-A31-v4_0.html)。言問小学校は想定最大規模の合成レイヤーで0.5 m以上3.0 m未満。河川別の出典を持たない合成レイヤーなので、学校地点の結果に特定の河川名を付けていません。 |
| 内水氾濫 | [郡山市 浸水深（内水はん濫）](https://www.geospatial.jp/ckan/dataset/072036-044)、2024-10-05メタデータ版。赤木地域公民館は0.5 m以上1.0 m未満。 |
| 高潮 | [A49 第1.0版 2020年度・東京都](https://nlftp.mlit.go.jp/ksj/gml/datalist/KsjTmplt-A49-v1_0.html)。言問小学校で3 m以上5 m未満。 |
| 土砂災害 | [A33 2018年度・東京都](https://nlftp.mlit.go.jp/ksj/gml/datalist/KsjTmplt-A33.html)。言問小学校は収録区域に交差せず、対象範囲は未確認。荒川区の第一日暮里小学校は警戒区域・急傾斜地の崩壊。区域区分と現象種別を別の分類項目から読みます。 |
| 津波 | [A40 第2.0版 2020年度・神奈川県](https://nlftp.mlit.go.jp/ksj/gml/datalist/KsjTmplt-A40-v2_0.html)。逗子市の久木小学校で0.3 m以上1 m未満。 |
| 想定地震 | [東京都 2022年度 都心南部直下地震](https://catalog.data.metro.tokyo.lg.jp/dataset/t000003d2000000390)。墨田区39地点。言問小学校で50 mメッシュの計測震度6.247。 |
| 確率論的地震ハザード | [防災科研 J-SHIS API](https://www.j-shis.bosai.go.jp/api-pshm-meshinfo)、2024年版（NIED作成版）。言問小学校は全地震・平均ケース、30年以内に震度6弱以上81.62 %。 |
| 表層地盤 | [防災科研 J-SHIS API](https://www.j-shis.bosai.go.jp/api-sstruct-meshinfo)、V4。言問小学校の250 mメッシュは砂州・砂礫州、AVS30 156.9 m/s、最大速度増幅率2.22。 |
| 標高 | 国土地理院の標高API（2026-12-18取得）。墨田区39地点。言問小学校は地盤標高 −0.4 m（1 mレーザ）。地盤標高と浸水深は別の表示項目です。 |

台風では、洪水・内水・高潮・土砂災害の各レイヤーを示します。対象範囲は、提供元が
明示したポリゴンを `coverage_file` に登録した場合に照合できます。区域ポリゴンだけの資料は
交差なしでも「対象範囲は未確認」と表示します。境界・区域内・確認済み対象範囲内での交差なし・
対象範囲外・未整備・読み込み失敗は別の表示です。地図の対象範囲を示す別ポリゴンが収録されていない浸水・土砂資料では、該当なしを確認できません。
地震の想定震度・確率論的ハザード・表層地盤には、個別の出典IDと `indicator`・`scenario` を記録します。

#### 地点データの更新とローカル取り込み

上の公式ページから、対象メッシュ・都県のZIPを取得します。ポリゴンのShapeを展開し、
`ogr2ogr -f GeoJSON -lco RFC7946=YES -t_srs EPSG:4326 OUTPUT INPUT` で変換します。
必要なら自治体の全照合点を余裕を持って含む範囲で切り出します。クリップで生じる
GeometryCollectionは面の成分を取り出します。この切り出し範囲は公式資料の対象範囲に流用しません。
編集した一時レシピは `format: "geojson"` にし、`file` を変換ファイルへ向けます。

| レイヤー | 原本 | `category_field`・分類 |
| --- | --- | --- |
| 河川洪水 | `A31-22_20_5339_SHP.zip` の `A31-20-22_20_5339.shp` | `A31_201`、公式の浸水深ランクコード |
| 内水氾濫 | 郡山市の `naisuihanran05miman.zip`、`naisuihanran05-1.zip`、`naisuihanran1-2.zip`、`naisuihanran2-5.zip` | ZIPごとの区分を属性に追記して結合（0.5 m未満、0.5–1 m、1–2 m、2–5 m） |
| 高潮 | `A49-20_13.GML.zip` | `A49_003`、原典の浸水深ラベル |
| 土砂災害 | `A33-18_13_GML.zip` | `A33_002` の 1＝警戒、2＝特別警戒。`detail_field: A33_001` の 1＝急傾斜地の崩壊、2＝土石流、3＝地すべり |
| 津波 | `A40-20_14_GML.zip` | `A40_003`、原典の浸水深ラベル |

```bash
python scripts/prepare_hazard_points.py "$GEOJSON_RECIPE" "$OBSERVATIONS" --shelter-csv "$GSI_SHELTER_CSV"
```

生成した地点JSONを比較・確認し、`format: "facility_observations"` のレシピに登録します。
元の図形の代わりに地点JSONを配信するため、ZIPや全国の図形をブラウザーに送りません。
資料更新に失敗した場合は既存の検証済みファイルを使えます。受領した資料の適用範囲や
座標を確認できない場合は、その自治体・施設の値を更新しないでください。
GSI標高は施設座標で照会し、施設IDをキーとした `elevation.observations_file` に
座標・標高・APIが返した `hsrc` を保存します。`skip_changed_locations: true` は
座標変更が見つかった地点だけを未確認にします。解像度の表記がない地点は未確認のままです。

施設台帳と備蓄は、利用条件を確認できた自治体公式CSVを `municipal` または
`facility_conditions` に登録します。PDFなどの場合は、資料の表・基準日を確認し、確認した
施設別の値のみをCSVに転記します。出典には版と `observed_on` を記載し、複数の基準日にまたがる
資料は分けます。条件CSVは、確認済みのGSI共通ID、所定の自治体施設ID、または名称・住所・座標が
一意に一致する行にだけ適用します。空欄は未確認です。同じ施設・項目を複数資料が指定した場合は、
資料を選び直せるようビルドで拒否します。

延床面積と `usable_sleeping_area_m2`（就寝に利用できると資料に明記された面積）は別項目です。
公表定員、実測就寝用面積からの参考容量、合成平面からの参考容量を併記します。
参考値には既存の目安1人あたり3.5 m²を使用し、判定には適用可能な容量の最小値を使います。
定員超過時は入力人数を保持したプレビューに承認不可の理由を表示します。
給水設備の基数、車いす対応トイレ、初期備蓄の採用値には出典を残します。食料・水は同じ施設の
両方を確認できた場合に初期在庫へ採用します。利用者が両方を入力すればそちらが優先されます。

墨田区の2025-07-29更新の公式一覧から、指定避難所37件を施設名と住所でGSIに照合し、
「誰でもトイレ」「エレベーター」の有無を参照項目として収録しました。有無欄から台数は
算出しません。住所・名称を確定できなかった行は適用を見送っています。

松阪市の2026-08-12カタログ掲載版では、指定避難所CSVの共通ID・名称・住所・座標をGSIと
照合し、106施設の想定収容人数を登録しています。飯高地域振興局の公表値は110人です。

彦根市の2026-03-31時点の災害備蓄品一覧は、施設名・住所と座標が一致した城南小学校・
河瀬小学校の2件を使います。飲料水は500 mL入りの本数からmLに換算し、食料は
カンパン・クラッカー、アルファ米、お粥の食数を合算します。城南小学校は216 L・880食、
河瀬小学校は132 L・890食です。倉庫や座標差のある施設は、避難所との対応を追加確認して
から登録してください。仮設トイレやろ水機の備蓄数は、常設のトイレ・給水設備の数に含めません。

「訓練で設定する設備停止」では、設備の1ユニット停止、給水設備の断水、指定設備への
電源供給停止、選択した区画への入場制限を設定できます。「停止条件を追加」で複数登録できます。
開始分・復旧分・対象を承認した
シナリオへ保存します。区画の制限中は入場経路を閉じ、区画内の設備を停止します。
退出は可能です。就寝区画も対象にできます。受付と全区画を結ぶ共用通路は、現在の合成平面では入場制限の対象外です。
WASMで指定時刻に発動・復旧し、ハザードや標高は停止条件の作成に使用しません。

#### 取得環境と再現手順

Cloudの既定プロキシでは一部の自治体、東京都データカタログ、J-SHISへのHTTP CONNECT
が403になります。このCloud環境の公開済み設定では、対象ホストの追加許可要求が拒否
されました。GitHubホストのランナーから同じ公式資料の取得を確認しました。
`地域の公式資料を確認` では、公開ファイルをダウンロードして短期の成果物
`official-regional-sources` を作ります。GitHub Secretsや公開サイトへの書き込みは不要です。
ブランチに登録した検証済み地点データは取得に失敗しても保持されます。
取得済みファイルのローカル持ち込みもできます。

東京都の資料に付属する「震度分布のメッシュコード体系」に従い、標準3次メッシュを
緯度・経度とも20分割します。CSVの計測震度と照合した地点だけを書き出します。

```bash
python scripts/prepare_tokyo_intensity.py "$TOKYO_INTENSITY_CSV" "$OBSERVATIONS" \
  --shelter-csv "$GSI_SHELTER_CSV"
python scripts/prepare_jshis_points.py
```

J-SHISの取得では墨田区のGSI座標を使い、確率と地盤を別のファイルに出力します。
レスポンスの版・メッシュコード・座標・値を検証するため、APIが使える環境で実行し、
差分を確認してから `deploy/region-data/geography/` に反映します。
ブラウザーはビルド済みの自治体・災害別JSONだけを読み込みます。

#### 全国の指定避難所を選んだ場合

自治体別の確認済み資料を優先します。全国GSI一覧の個別の指定避難所を選ぶと、不足している
標高・表層地盤と、選択災害に対応する公開レイヤーを `/region-point/` で補います。
この同一オリジンの窓口は、配信済みGSI一覧にある共通IDと座標を検証してから、固定した
国土地理院・重ねるハザードマップ・J-SHISの配信先に照会します。標高の解像度、取得日、
地震モデルと確率指標、地形の参照リンクを、確認できた範囲で出典とともに保存します。
成功した地点データはブラウザーと配信側でキャッシュします。施設未選択時、既存の承認済み
シナリオを開いたとき、計算の再開時には地点照会を行いません。静的ファイルだけを置くサーバー
では、配信済みのデータを利用できます。ローカルの `scripts/serve_static_site.py` は地点照会に対応します。

洪水・内水・高潮・津波・土砂災害の補完は、ハザードマップポータルのズーム17の公開タイルで
施設地点の画素を読みます。公表凡例の色に一致する場合に区分を示します。透明、未配信、送信失敗、
区分未確認を可能な範囲で区別し、白地・透明から安全性や資料の対象範囲を判断しません。
施設の被害、設備停止の時間、避難者数はハザードから算出しません。

人口メッシュは国土数値情報「500 mメッシュ別将来推計人口（R6国政局推計）」を使用します。
2020年国勢調査に基づく配分値と2050年推計を、施設を中心とする5×5区画で切り替えて
確認できます。原典の複数行が異なる値を示す区画も欠測として扱います。推計値を参照資料として
シナリオに保存します。避難者の年齢・世帯構成には自治体単位の国勢調査を使います。

```bash
python scripts/prepare_population_mesh.py 500m_mesh_2024_SHP.zip \
  deploy/region-data/population/japan-500m-r6.csv.gz
python scripts/prepare_national_census.py deploy/region-data/population/japan-2020.json.gz
```

利用者向けのe-Stat API利用クレジットは、シナリオのプレビューにある「出典・基準値・モデルの仮定」で確認できます。
人口更新に使うGitHub Secretは取得ジョブに限ります。出典台帳には国勢調査の調査時点と表IDを
保存します。追加の全国年齢データは市区町村の公表集計を使い、75歳以上は一つの区分、
年齢不詳は対象外です。既に照合済みのより細かい自治体統計は優先されます。
通常のビルドは収録済みの国勢調査とメッシュを読み、対象地域だけを配信します。
