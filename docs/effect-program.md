# EffectProgram runtime

> **#430から**：EffectProgramを確かめて予定するのは、Rustの中核（`native/core/src/program.rs`）だけです。中核が予定できる操作は、介入の文の読み取りが作る6つ（`add_staff`、`add_toilet`、`facility_outage`、`water_outage`、`add_evacuees`、`depart_evacuees`）です。ほかの操作のprogramは、画面・API・CLIのどこからも予定できません（中核が`Unsupported`で断ります）。それらのイベントを処理する中核の規則は残っていて、記録した世界（`native/core/tests/data/`）と全経路のゲートの0分に予定した記録（`fixtures/gate-scheduled-programs.json.xz`）で確かめます。下の「導入済みprimitive」の表は、PythonがEffectProgramを予定していたとき（#430より前）の仕様です。

EffectProgramの版付き契約（`program::EffectProgram`。読むときは`of_json`、正準JSONは`dump_json`）と、確かめと予定は中核の`native/core/src/program.rs`にあります。中核はProvider、HTTP client、UI、生成コードを使いません。opはprimitiveの名前です。未知のoperatorや未宣言parameter fieldは拒否します。

`compiler_provenance.compiler_kind`は、programを作ったものです。`offline_rule`（文章の規則による読み取り）、`llm`（AIによる読み取り）、`manual`（画面の組み立て、#584）のどれかです。

## 作用の目録（#584）

中核が予定できる操作の目録は`program::catalog`で、`GET …/contracts`の`executable_effect_primitives`として両版が同じものを返します（[APIリファレンス](api-reference.md#projectと介入の流れ)）。画面の「この時刻から分岐を作る」は、この目録から介入を組み立てます。画面は作用の規則を持たず、組み立てたprogramは中核がプレビューで確かめます。

各項目は、`op`、画面に出す名前`label`、登録表の説明`description`、`target_kinds`、設備を対象にするときの設備の種類`target_facility_kinds`（空ならどれでも）、`units`、`required_policies`、`timed`（期間のある操作）、`end_required`（終わりの時刻が要る操作。今は`water_outage`だけ）、画面が尋ねる`parameters`を持ちます。`parameters`の各項目は`name`、`label`、`unit`（画面に出す単位）、登録表（`native/core/src/interpret/primitives.json`、AIに渡すschemaと同じもの）の`type`と、あれば`minimum`・`maximum`・`default`・`enum`、`required`です。尋ねないparameterは既定の値になります（`add_evacuees`の世帯人数・移動の手段・言語・受け入れ先、`water_outage`の`outage`）。目録の範囲は、中核の確かめが受け付ける範囲と同じであることを、中核のテスト（`native/core/tests/programs.rs`）が確かめます。

画面が組み立てるprogramは、目録の`op`、対象（`target_selector`の`kind`と`target_id`）、`parameters`、開始は分岐する時刻（`simulation_start_minute`も同じ）、期間のある操作は続ける時間から決めた`end_minute`、`units`は目録の`units`の最初、`policy_dependencies`は目録の`required_policies`、`source_id`と`compiler_version`は`screen-builder-v1`、`support_mode`は`native`、`compiler_kind`は`manual`です。`program_id`は乱数（`manual-`とuuid）、`narrative`と`source_text`は組み立てた内容の日本語の説明です。

目録に操作を足すときは、中核で予定できるようにし（`program::supports`、#474）、`program.rs`の`FORMS`に名前と尋ねるparameterを足します。画面が今選べる対象は区域（`zone`）と設備（`facility`）です。ほかの種類（職員、人、経路など）を取る操作を足すときは、画面の`targetsOf`にその種類の選び方を足します。

## 導入済みprimitive

| Operator | 対象と単位 | 前提と動作 |
|---|---|---|
| set_facility_availability | 施設1件、facility_unit。working_unitsは0–1000 | 有効期間中の稼働単位数に上限を設けます。現在の値より稼働可能数を増やさず、使用中の単位数より下げません。0にした施設は向かう先に選ばれず、列にいる人は離れて選び直します（#571、[05](mathematical-models/05-facilities-resources.md)）。 |
| facility_outage | 施設1件、facility_unit。unitsは1–1000 | 互換用形式で、上限付き稼働単位数を減らします。同じ可逆modifier stackを使います。 |
| deliver_resource | 資源ID1件、そのIDで定義された単位 | resource_ledger_v1が必要です。正の数量を既存の台帳handlerで一度適用します。 |
| modify_supply_schedule | 既知のshipment 1件、minute | operational_events_v1が必要です（生成Scenarioは持ちます。#65）。遅らせる納入がない4日未満の生成Scenarioでは、対象がないので適用できません。既存handlerで未到着shipmentを遅らせる一回操作です。 |
| set_staff_availability | staff 1人、staff_member | operational_events_v1が必要です。生成Scenarioは期間によらず持ちます（#65。それ以前は4日以上の場合だけ）。既知staffをend_minuteまで勤務不可にし、期限時に復帰します。不在の資格者を待つ支援依頼は、KPI「勤務していない資格者がいる支援待ち依頼分数（時間外・不在）」（`support_wait_staff_off_shift_request_minutes`）に数えます。このKPIは、#74で勤務時間外だけから不在にも広げました。 |
| water_outage | water station 1台、または設備があるZone。water_supply | operational event stateとWorldState v6のresource_service_v1が必要です。生成Scenarioは期間によらず両方を持ちます（#65）。既存の停止・復旧handlerを使います。 |
| set_ambient_noise | zone 1件、normalized_noise_0_1。levelは0–1 | 任意導入のzone_environment_v1 policyが必要です。既存心理Policyによる休息・睡眠中の疲労回復を変えます。stressやKPIへ直接書きません。 |
| modify_demand_rate | zone 1件、relative_action_rate。確率とrest/sleep決定間隔の倍率は0.5–2 | 任意導入のzone_environment_v1 policyが必要です。Zone内の1 actionに対するsoftmax選択重みを変えます。rest/sleepの決定間隔は設定範囲に制限します。water/meal actionにはresource_service_v1も必要です。 |
| add_staff | zone 1件、staff_member。countは1–100 | 決定的IDで通常支援staffを追加します。総staff数は100人以下です。一回限りの構造変更です。 |
| add_toilet | zone 1件、toilet_stall。countは1–20 | 1ユニット設備を追加します。設備総数は200以下です。一回限りの構造変更です。agent_dynamics v3のScenarioでは、追加したトイレを在所者全員へ知らせます（v2以前では既存の在所者は知りません）。図面のあるScenarioでは`geometry_overlay` schema_version 4が必要で、生成器と同じ格子規則で空き位置に置きます。置けない場合や版4未満の場合は適用不可です。 |
| add_temporary_space | zone 1件、person_capacity。people_capacityは1–1000、sleeping_capacityは0–1000でpeople_capacity以下 | `simulator_extensions.enabled`で作られるtemporary_spaces_v1が必要です。新しく生成するScenarioは有効にします（#80。それ以前に保存したScenarioは対象外）。end_minuteまでZoneの定員を増やし、到着者の受け入れ判定に使います。図面上の部屋は作りません（部屋は`temporary_room_geometry`）。Zoneごとの一時定員は予定中の分を含めて1000人までです。 |
| staff_task_order | 待機中のstaff 1人、staff_task_order | 清掃・保守・情報提供・受付・巡回のどれかを、いまの時刻に1件指示します。職員は経路を歩いて作業し、完了を記録します。技能のない職員への指示は承認前に却下し、理由を日本語で返します。誰も技能を持たなければ`no_qualified_staff`（担当変更`set_staff_role`、保守なら修理の手配`facility_repair`を案内）、ほかの職員が持っていれば`staff_lacks_task_skill`（その職員を挙げる）です。生成Scenarioには清掃・保守の技能を持つ職員がいません（#75）。 |
| transfer_equipment | 図面上の位置を持つ待機中の設備1台、metre_2d | geometry_overlay_v1が必要です。つながった別のZoneへ設備とその提供地点を恒久的に移します。給水所と配食所は、同じZoneにいる担当技能（`resource_service`の`water_staff_skill`・`meal_staff_skill`）の職員だけが受け持つので、移設先にその職員がいなければ承認前に却下します（#83）。職員は設備と一緒には移りません。 |

zone_environment_v1は任意設定で、既存Zoneに限定されます。編集係数は仮定のsource IDを持ち、範囲を制限します。設定を省けばoperatorはcompiler previewから外れ、追加runtime stateも作りません。実測音、臨床的睡眠障害、群集移動、照明、温度、情報伝播、施設固有需要、任意のmodel config変更は表現しません。対応Policyが追加されるまでは未対応です。

## 検証とschedule

`program::validate`（WASMの`Simulation.validateEffectProgram`）は、対象、parameter、単位、導入済みPolicy、時刻、効果数、queue上限、guard対象、使用中設備、effect間の競合を、世界を変えずに確かめ、問題を文の並びで返します。

`program::schedule`（`PlainRun::apply_effect_program`、WASMの`Simulation.applyEffectProgram`）は確かめをやり直し、問題があれば世界を変えずに`EffectProgram could not be scheduled: …`の誤りにします。問題がなければ、programの記録（`effect_program_v1`の名前空間）と開始・期限eventを世界に書きます。`end_minute`はRunの長さ（duration）まで入れられます。durationちょうどの`facility_outage`と`water_outage`は、Runの終わりまで続くものとして予定し、期限eventは作りません（eventはRunの中の分にしか予定できないため。`facility_outage`は#622から）。途中で誤りになったときは、書く前の世界に戻します。書いた後の世界全体の検証（#250のE6）はしません。受領（`program::Receipt`）はprogram hashと予定したevent IDを持ち、分岐の子の保存したRunの`fork`の行に残ります。

## 保存した点からのBranch

Projectの介入は、Branchの`intervention-preview`と`intervention-apply`で作ります（[APIリファレンス](api-reference.md#projectと介入の流れ)）。previewは指定minuteの世界を戻し、画面が組み立てた`program`（上の「作用の目録」）か、文章を読み取ったprogramを確かめ、元Branchを変えません。applyはpreview ID、program hash、明示承認、child IDを要求します。serverはpreviewとの対応を検証しますが、誰がクリックしたかは認証しません。

applyは、指定minuteの世界を保存したRunから戻し（その分以前で一番近い保存した点に戻して計算し直します）、previewが見たstate hashと一致することを確かめてから、子Branchを作ってprogramを予定します（中核の`compute::Procedure::fork`、#476）。却下時に元Branchや兄弟Branchは変わりません。以前の画面の`POST /api/v1/demo/branch-plan`（idempotency keyつきのApprovedPlan）は#376でなくしました。

Program ID、effect ID、modifier IDは安定しています。eventにはeffect ID、source ID、可能な場合は親原因、compiler種別・版、source文章SHA-256、仮定、単位、依存Policyを記録します。元文章は世界へ複製しません（記録はsource文章のSHA-256だけです）。資源配布、shipment遅延、staff不在、水停止は既存の型付きhandlerが処理します。

施設稼働modifierは、有効な稼働単位数のうち最も厳しい上限を適用します。各期限は自身のmodifier IDだけを除き、残りの上限または保存した基準値に戻します。modifierと競合する直接の故障・復旧やBranch availability変更は拒否します。modifierの期間は[`start_minute`, `end_minute`)で、確かめ（`program::validate`）は終わりの分にはmodifierがもうないものとして扱います。そのため、`facility_outage`の期限eventは、同じ分のほかのevent（Scenarioの`facility_outage`・`facility_recovery`、同じprogramの次の`facility_outage`の開始）より先に処理します（priority −10。#679、#680）。staff不在と水停止には明示的な復旧eventがあります。一回限りの操作には期限を指定できません。

GuardExpressionは上限付きASTです。最大20 node、深さ4、固定fieldと比較・boolean operatorのみを許可します。dispatcherはASTを直接解釈し、Python eval、コード実行、動的import、event trigger chainを使いません。guardがfalseなら抑止eventだけ記録し、対象subsystemは変えません。`target.*`と`zone.occupancy`は、その効果の対象（施設・区画）で評価します。図面の変更の操作は対象をpayloadの`target_id`に持つので、それも対象として読みます（#194）。`eq`・`ne`は、数値（整数・小数）どうしなら数として比べ（`0`と`0.0`は等しい）、真偽値と数値は等しいとみなしません（#196）。開始がguardで抑止された効果の期限切れも、抑止として記録します（環境の変更を含む。#195）。guardは開始のeventだけが持ちます。開始が適用されたあとに予定へ入るevent（職員の復帰、遅らせた配送、歩いて来る到着の歩きの終わり。phaseは`derived`）は、始まったことの続きなのでguardを写さず、もう一度評価しません（#89）。

任意のeffect_program_v1とzone_environment_v1の状態は中核の世界の名前空間で、保存した点（`archive::SavedPoint`）にも入ります。#430より前のPythonのCheckpointは`model_versions`に`effect_program_interpreter=1`を記録していましたが、そのCheckpointは今は読みません（#368の決定2）。
