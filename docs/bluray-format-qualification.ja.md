# Blu-ray の形式の検証

[English](bluray-format-qualification.md) | 日本語

Blu-ray で、さらに別の音声や映像の形式をそのまま保つ変更を提案するときは、このチェックリストを使う。素材、書き出したディスク、
再生を別々に比べる。DiscCraft のリビジョン、道具の版、選んだプレイリスト、ストリームの PID、テストで使った範囲やトリムを記録する。

## 形式の資料

資料は 2026 年 12 月 11 日に確かめた。

| 分野 | 資料 |
| --- | --- |
| HD の Blu-ray と Ultra HD Blu-ray | Blu-ray Disc License Office は、2D の BD-ROM の Part 3 v2.5 を ROM2 に、Ultra HD の Part 3 v3.2 を ROM4 に挙げている。ROM4 には UDF 2.50 のディスクのファイルシステムもある。BDMV のアプリケーションの構造と、ディスクに特有のトランスポートの制約には、当てはまる Part 3 を使う。[ROM2](https://blu-raydisc.info/format-spec/rom2-spec.php)、[ROM4](https://blu-raydisc.info/format-spec/rom4-spec.php)、[仕様書の入手のしかた](https://blu-raydisc.info/format-spec/study-eval-how-to.php)。 |
| 映像とトランスポート | AVC と HEVC がエレメンタリーストリームを定める。H.222.0 が、TS と PES を含む MPEG-2 Systems を定める。[ITU-T H.264 V16](https://www.itu.int/ITU-T/recommendations/rec.aspx?rec=H.264)、[ITU-T H.265 V11](https://www.itu.int/rec/T-REC-H.265-202601-I/en)、[ITU-T H.222.0](https://www.itu.int/rec/T-REC-H.222.0-202504-I/en)。 |
| HDR10 と HDR10+ | PQ と色のパラメーター、マスタリングディスプレイのメタデータ、あれば MaxCLL と MaxFALL を確かめる。HDR10+ は ST 2094-40 の動的メタデータを足す。[BT.2100](https://www.itu.int/rec/R-REC-BT.2100-3-202502-I/en)、[ST 2086](https://pub.smpte.org/pub/st2086/st2086-2018.pdf#page=4)、[ST 2108-1](https://pub.smpte.org/doc/st2108-1/20180830-pub/st2108-1-2018.pdf#page=7)、[ST 2094-40](https://pub.smpte.org/doc/st2094-40/20200409-pub/st2094-40-2020.pdf)、[HDR10+ Technologies（2025 年 12 月）](https://hdr10plus.org/wp-content/uploads/2025/12/HDR10_Ecosystem_updated_Dec2025.pdf#page=8)。 |
| Dolby Vision | Dolby は、プロファイル 7 に要る、ベースレイヤーとエンハンスメントレイヤーの完全なそろえ方を説明している。最小（MEL）と完全（FEL）の両方のエンハンスメントレイヤーの素材で確かめる。[Dolby Vision のプロファイル](https://ott.dolby.com/OnDelKits/Dolby_Vision_Online_Delivery_Kit/v1/Documentation/Specs/Visio_Profiles/help_files/topics/c_dovi_profiles_public.html)、[プロファイルの注](https://ott.dolby.com/OnDelKits/Dolby_Vision_Online_Delivery_Kit/v1/Documentation/Specs/Visio_Profiles/help_files/topics/c_notes_profile_public.html)。 |
| Dolby Atmos と DTS-HD Master Audio | Atmos は、ロスレスの Dolby TrueHD でも、非可逆の Dolby Digital Plus でも運べる。DTS-HD MA は DTS のロスレスの拡張（XLL）を使う。これらは別々のトラックとしてテストする。[Dolby Atmos for home theater](https://professional.dolby.com/siteassets/tv/home/dolby-atmos/dolby-atmos-for-home-theater.pdf#page=12)、[ETSI TS 102 366](https://www.etsi.org/deliver/etsi_ts/102300_102399/102366/01.04.01_60/ts_102366v010401p.pdf)、[ETSI TS 102 114](https://www.etsi.org/deliver/etsi_ts/102100_102199/102114/01.05.01_60/ts_102114v010501p.pdf)。 |
| ナビゲーション | BDA の概要が、HDMV、Interactive Graphics（IG）、Presentation Graphics（PG）、BD-J を説明している。[BDA のナビゲーションの概要](https://us.blu-raydisc.com/wp-content/uploads/sites/2/2019/09/bdj_gem_application_definition-15496.pdf#page=19)。 |

公開されているコーデックとトランスポートの仕様は、オーサリングの道筋の一部を説明している。ディスクに特有の PES の信号、
TrueHD に添える AC-3 のタイミング、バッファーの制約、UHD の BDMV の拡張には、それぞれの裏付けが要る。
[音声の追跡用のイシュー #74](https://github.com/mOqOm/DiscCraft/issues/74) と
[UHD の追跡用のイシュー #75](https://github.com/mOqOm/DiscCraft/issues/75) を参照。

## 素材と書き出したイメージを調べる

手に入る、暗号化されていないテスト素材を使う。`source.mkv` と `disc.iso` は自分のパスに置き換える。下の外部のコマンドは、
libbluray 付きの FFmpeg 8.1.1、dovi_tool 2.3.4、hdr10plus_tool 1.7.2 で確かめた。

```text
ffprobe -v error -show_streams -of json "source.mkv"
ffprobe -v error -show_streams -of json "bluray:disc.iso"
ffprobe -v error -select_streams v:0 -read_intervals "%+#64" -show_frames -show_entries frame=best_effort_timestamp_time,color_transfer:frame_side_data -of json "bluray:disc.iso"
disccraft-cli check-disc --streams --json "disc.iso"
```

libbluray を有効にしたビルドでは、`bluray:` でイメージを開いてストリームを調べられる。タイトルが複数あるディスクを比べるときは、
入力の前に `-playlist N` を渡して特定のプレイリストを選ぶ。どのビデオの番号と PID が、どのレイヤーを運ぶかを記録する。
`check-disc --streams` は、どのストリームのファイルの H.264 と MPEG-2 も、プレーヤーのデコーダーが受け取るように読んで検査する
（ヘッダー、レベルの上限、要ると言っているバッファー、時刻、パケットの届き方）。HEVC は読まない。

メタデータを短く抜き取りで確かめる次の例は、エンハンスメントレイヤーが別に、2 番目のビデオの番号にあるものとしている。
ほかの配置では、RPU を含むビデオのストリームを選ぶ。一時ファイルは手元の作業フォルダーに書く。

```text
ffmpeg -v error -i "bluray:disc.iso" -map 0:v:0 -c:v copy -frames:v 64 -f hevc base.hevc
ffmpeg -v error -i "bluray:disc.iso" -map 0:v:1 -c:v copy -frames:v 64 -f hevc enhancement.hevc
hdr10plus_tool extract -i base.hevc -o hdr10plus.json
dovi_tool extract-rpu -i enhancement.hevc -o rpu.bin
dovi_tool info -i rpu.bin -s
```

短い調べで分かるのは、その範囲に何があるかだけ。形式を保つと言うには、クリップの境目も含めて、書き出した範囲全体で比べる。

## 受け入れの確認

| 場合 | 書き出したものでの確認 |
| --- | --- |
| HD の AVC または UHD の HEVC | プロファイル、解像度、走査、フレームレート、ビット深度、色、意図した映像の中身を比べる。エレメンタリーストリームを比べるときは、多重化し直したことによる区切りと、繰り返されるヘッダーを考えに入れる。音と映像のずれ、クリップとチャプターの境目を確かめる。 |
| HDR10 と HDR10+ | 静的メタデータと、表示される同じコマでの ST 2094-40 の中身を比べる。HDR10+ だけのものと、HDR10+ と Dolby Vision の両方を持つイメージで試す。HDR10 への切り替え（フォールバック）を確かめる。 |
| Dolby Vision | プロファイル 7 の MEL と FEL で、ベースレイヤー、エンハンスメントレイヤー、RPU を、時間のそろい方も含めて比べる。エンハンスメントレイヤーのないプロファイル 8.1 の入力で試し、黙ってプロファイル 7 として書き出されないことを確かめる。 |
| TrueHD Atmos | Atmos の拡張を含めて、TrueHD のアクセスユニットを比べる。M2TS の中で、添える AC-3 の置き場所とタイミングを確かめる。MKV の別の AC-3 のトラックは、入力についての観察にすぎない。音声が途中で切れることの検出を試せるよう、十分早く終わるタイトルを含める。 |
| Dolby Digital Plus Atmos と DTS-HD MA | E-AC-3 の中身と Atmos の拡張を、DTS-HD MA では DTS のコアと XLL の中身を比べる。チャンネルの構成、サンプリング周波数、タイミング、意図した音声の範囲全体を確かめる。 |
| ディスクとメニュー | BDMV の参照、プレイリストとクリップの構造を確かめる。別のプレーヤーで、チャプターの移動、音声と字幕の選択、ポップアップメニュー、タイトルの再開を試す。実機で再生できると言うには、対応するプレーヤー、ディスプレイ、AV アンプで、表示される HDR のモードと音声のビットストリームの形式を確かめる。 |

## 基準となる観察

alpha.28 では、試した 10 枚の参照イメージのうち 1 枚が、DiscCraft の HDMV の構造の検査を通った。HD のイメージ 4 枚は、
対応していない BD-J のタイトルを報告した。UHD のイメージ 5 枚は、対応していないインデックスとムービーオブジェクトの版を報告した。
そのうち UHD のイメージ 3 枚を直接調べると、`INDX0300` と `MOBJ0300` だった。

別々のストリームの調べで、同じ UHD のイメージの、ベースの HEVC のストリームに HDR10+ が、別の HEVC のストリームに
プロファイル 7 の MEL の RPU があることを確かめた。別の HDMV の参照イメージは DTS-HD MA のトラックを 2 つ持ち、構造の検査を通った。
TrueHD Atmos は MKV の入力で、Dolby Digital Plus Atmos はイメージの中の M2TS のストリームで確かめた。

DiscCraft の alpha.28 の Blu-ray の読み込みは、それぞれの HD のトラックから DTS のコアか、あれば添えられた AC-3 を取り出し、
HEVC のプレイリストは断る。[alpha.28 の読み込みのコード](https://github.com/mOqOm/DiscCraft/blob/v0.1.0-alpha.28/crates/engine/src/commands/bluray.rs)
を参照。これらの観察は、素材のストリームと構造の読み取りについてのもの。書き出しで形式を保つことと実機での再生は、
別の受け入れの確認のまま。
