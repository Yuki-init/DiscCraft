# 素材の帰属

assets/ の各ファイルの横に `<ファイル名>.attribution` を置き、この表に 1 行足す。`cargo xtask assets` が検査する。
一緒に作ったファイルのフォルダー（アプリのアイコンの各サイズなど）は、フォルダーの `LICENSE.txt`（`SPDX-License-Identifier:` の
行が要る）で中のファイル全部の代わりにでき、この表にはフォルダーで 1 行（`assets/app-icon/`）。

```
author: 作者名
source: 入手元の URL、またはオリジナルなら "original"
license: CC0-1.0
```

使えるライセンス（ArtCraft の決まり、storytold/craft-contrib の standards/licences.md と同じ。式のどの識別子もこの一覧にあること）:

- ISC
- MIT
- BSD-2-Clause
- BSD-3-Clause
- Apache-2.0
- Apache-2.0 WITH LLVM-exception
- Unicode-3.0
- Zlib
- BSL-1.0
- 0BSD
- Unlicense
- IJG（Independent JPEG Group の成果に基づくことも書く）
- NCSA
- CDLA-Permissive-2.0
- CC0-1.0
- CC-BY-4.0
- CC-BY-SA-4.0
- OFL-1.1
- Ubuntu-font-1.0
- Bitstream-Vera
- MIT-open-group、HPND、X11（この 3 つは ArtCraft の一覧にない。Linux のパッケージに入れるウィンドウのライブラリのため）
- LicenseRef-Public-Domain（前の書き方の LicenseRef-PublicDomain も通る）
- MPL-2.0（改変せずに使う場合のみ。コピー・改変・`[patch]` はしない）

Adobe Encore の素材（テンプレート、ボタン、背景、アイコン、フォント、サンプル）は一切使わない。

## 一覧

| パス | 作者 | ライセンス | 出典 |
|---|---|---|---|
| assets/icons/photocraft-48.png | PhotoCraft のオーナー（ArtCraft で描いた原画をベクター化した PhotoCraft のアプリのアイコン） | MIT OR Apache-2.0 | [PhotoCraft の assets/app-icon（0fb40c5）](https://github.com/storytold/photocraft/blob/0fb40c534a8f2ca2e1aa6182f7ab06ae9fbed32e/assets/app-icon/hicolor/48x48/apps/ai.storyteller.photocraft.png)。改変なし。ツールバーの「メニューを PhotoCraft で編集」 |
| assets/app-icon/ | DiscCraft プロジェクト（ビーバーのアプリのアイコン。2026-11-20 に作者が Google の Gemini の画像生成で作った 1024 × 1024 の原画 disccraft.png と、そこから `cargo xtask icons` で作った各サイズ: hicolor/、disccraft.ico、disccraft-1024.png、disccraft.icns。フォルダーの LICENSE.txt） | MIT OR Apache-2.0 | このリポジトリ。プログラムのウィンドウと exe、インストーラーとショートカット、macOS のアプリ、Linux のデスクトップ登録・AppImage・Flatpak のアイコン |
| docs/quality/ | Sveriges Television AB（SVT）の SVT Open Content Video Test Suite 2022 – Natural Complexity （waterfall と smithy、Rec. 709）から作った画質の比べの絵（縮小、DiscCraft と ffmpeg での圧縮、切り抜き、2 倍の拡大。元の映像と、それぞれの作り方の絵を 1 枚ずつ。フォルダーの LICENSE.txt） | CC-BY-4.0 | ftp://svtopencontent.svt.se/pub/svt_videotestsuite_natural_complexity/REC709/ （ライセンスは同じフォルダーの説明書 v1.3 にある）。docs/quality.md / .ja.md の「見た目の比べ」 |

## Linux の AppImage と .tar.gz に入れるライブラリ

リポジトリには置かない。`packaging/linux/package.sh` が、ビルドする Ubuntu のパッケージから、改変せずに、そのパッケージの著作権の表示と一緒に
プログラムの横の `lib` に入れる。DiscCraft は、システムに同じ名前のライブラリがないときだけ開く。

| ファイル | 作者 | ライセンス | 出典 |
|---|---|---|---|
| lib/libwayland-egl.so.1 | Wayland の作者（Kristian Høgsberg、Intel Corporation、Benjamin Franzke、Collabora, Ltd. ほか） | MIT | [Wayland](https://gitlab.freedesktop.org/wayland/wayland)（Ubuntu のパッケージ libwayland-egl1）。表示は NOTICE と lib/libwayland-egl1.copyright |
| lib/libxkbcommon.so.0 | Daniel Stone、Ran Benita、Intel Corporation、Dan Nicholson、Francisco Jerez、The Open Group、Silicon Graphics Computer Systems, Inc.、Digital Equipment Corporation、Joseph Adams | MIT AND MIT-open-group AND HPND | [libxkbcommon](https://github.com/xkbcommon/libxkbcommon)（Ubuntu のパッケージ libxkbcommon0）。表示は NOTICE と lib/libxkbcommon0.copyright |
| lib/libxkbcommon-x11.so.0 | libxkbcommon.so.0 と同じ | MIT AND MIT-open-group AND HPND | [libxkbcommon](https://github.com/xkbcommon/libxkbcommon)（Ubuntu のパッケージ libxkbcommon-x11-0、libxkbcommon0 と同じ版）。表示は NOTICE と lib/libxkbcommon-x11-0.copyright |
| lib/libxcb-xkb.so.1 | Bart Massey、Jamey Sharp、Josh Triplett | X11 | [libxcb](https://gitlab.freedesktop.org/xorg/lib/libxcb)（Ubuntu のパッケージ libxcb-xkb1）。表示は NOTICE と lib/libxcb-xkb1.copyright |

## Linux の AppImage の先頭のプログラム

AppImage の先頭には、残りの部分をマウントして DiscCraft を起動する、別のプログラム（AppImage のランタイム）が付く。リポジトリには置かない。
`packaging/linux/appimage-runtime.sh` が、できあがったものを決めたアドレスから取り、改変せずに使う。中に入っているのは次の通り。表示と
ライセンスの全文は NOTICE、全部のソースは各リリースの `disccraft-<版>-appimage-runtime-source.tar.gz`。

LGPL-2.1 は上の一覧にない。このプログラムの中の libfuse にだけ使える（AGENTS.md のルール 4）。

| 部分 | 作者 | ライセンス | 出典 |
|---|---|---|---|
| type2-runtime 20251108（プログラム全体） | probonopd（AppImage プロジェクト） | MIT | [type2-runtime](https://github.com/AppImage/type2-runtime) の dd6cebed |
| libfuse 3.15.0（ランタイムの作者が `patches/libfuse/mount.c.diff` で変えたもの） | Miklos Szeredi、Csaba Henk、SUSE Linux Products GmbH、Tejun Heo、Red Hat, Inc.、Giulio Benetti ほか | LGPL-2.1 | [libfuse](https://github.com/libfuse/libfuse) |
| squashfuse 0.5.2 | Dave Vasilevsky、Phillip Lougher | BSD-2-Clause | [squashfuse](https://github.com/vasi/squashfuse) |
| zstd 1.5.6 | Meta Platforms, Inc. ほか | BSD-3-Clause | [zstd](https://github.com/facebook/zstd)（Alpine Linux 3.21 のパッケージ） |
| zlib 1.3.1 | Jean-loup Gailly、Mark Adler | Zlib | [zlib](https://github.com/madler/zlib)（Alpine Linux 3.21 のパッケージ） |
| mimalloc 2.1.7 | Microsoft Corporation、Daan Leijen | MIT | [mimalloc](https://github.com/microsoft/mimalloc)（Alpine Linux 3.21 のパッケージ） |
| musl 1.2.5（C のライブラリ） | Rich Felker ほか | MIT | [musl](https://musl.libc.org/)（Alpine Linux 3.21 のパッケージ） |

## Craft のクレートがプログラムに入れるテーマ、アイコン、フォント、表

リポジトリには置かない。DiscCraft が使う Craft のクレート（craft-libs、FilmCraft、EffectCraft、egui）が、ビルドのときにプログラムに入れる。
表示とライセンスの全文は NOTICE。Craft の版を上げたときは、その版の NOTICE と ATTRIBUTION.md、アイコンの ATTRIBUTION.md
（`crates/ui-contract/icons/`）と比べる。

| 部分 | 作者 | ライセンス | 出典 |
|---|---|---|---|
| テーマ Nord の色 | Sven Greb | MIT | [Nord](https://github.com/nordtheme/nord)（craft-theme） |
| テーマ One Dark の色 | GitHub Inc. | MIT | [Atom](https://github.com/atom/atom) の one-dark-ui と one-dark-syntax（craft-theme） |
| テーマ Gruvbox の色 | Pavel Pertsev | MIT | [Gruvbox](https://github.com/morhetz/gruvbox)（craft-theme） |
| テーマ Solarized Light の色 | Ethan Schoonover | MIT | [Solarized](https://github.com/altercation/solarized)（craft-theme） |
| テーマ Tokyo Night の色 | Enkia | MIT | [Tokyo Night](https://github.com/enkia/tokyo-night-vscode-theme)（craft-theme） |
| アイコン Lucide 1.63.0 | Lucide の作者たち、Cole Bemis（Feather から来たもの） | ISC AND MIT | [Lucide](https://github.com/lucide-icons/lucide)（craft-ui-contract） |
| アイコン Phosphor 2.0.8（Craft のアプリが描き足したものは MIT OR Apache-2.0） | Phosphor Icons | MIT | [Phosphor](https://github.com/phosphor-icons/core)（craft-ui-contract） |
| アイコン IBM Carbon 11.119.0 | IBM Corp. | Apache-2.0 | [Carbon](https://github.com/carbon-design-system/carbon)（craft-ui-contract） |
| アイコン Tabler Icons 3.50.0 | Paweł Kuna | MIT | [Tabler Icons](https://github.com/tabler/tabler-icons)（craft-ui-contract） |
| フォント Inter | The Inter Project Authors | OFL-1.1 | [Inter](https://github.com/rsms/inter)（craft-ui-contract、FilmCraft、EffectCraft） |
| フォント Noto Serif | The Noto Project Authors | OFL-1.1 | [Noto](https://github.com/notofonts/latin-greek-cyrillic)（FilmCraft、EffectCraft） |
| フォント JetBrains Mono | The JetBrains Mono Project Authors | OFL-1.1 | [JetBrains Mono](https://github.com/JetBrains/JetBrainsMono)（FilmCraft、EffectCraft） |
| フォント Ubuntu Light | Canonical Ltd. | Ubuntu-font-1.0 | [egui の epaint_default_fonts](https://github.com/storytold/egui) |
| フォント Hack | Source Foundry Authors、Bitstream Inc. | MIT AND Bitstream-Vera | [Hack](https://github.com/source-foundry/Hack)（egui の epaint_default_fonts） |
| フォント egui-icons（emoji-icon-font の 5 文字） | John Slegers | MIT | [emoji-icon-font](https://github.com/jslegers/emoji-icon-font)（egui の epaint_default_fonts） |
| PDF の標準の 14 書体の代わりのフォント | Foxit Software Inc.、PDFium Authors | BSD-3-Clause | [PDFium](https://pdfium.googlesource.com/pdfium/)（craft-libs の hayro-interpret） |
| PDF の日本語・中国語・韓国語の文字コードの表（CMap。絵も字形もない、文字コードの表） | Adobe | BSD-3-Clause | [cmap-resources](https://github.com/adobe-type-tools/cmap-resources)（craft-libs の hayro-cmap） |
| CMYK の色のプロファイル CGATS001Compat-v2-micro | Clinton Ingram | CC0-1.0 | [Compact-ICC-Profiles](https://github.com/saucecontrol/Compact-ICC-Profiles)（craft-libs の hayro-interpret） |
| 文字と地域の表（CLDR 48.2.1 など） | Unicode, Inc. | Unicode-3.0 | [ICU4X](https://github.com/unicode-org/icu4x)、craft-i18n |
| XPM の絵の色の名前 | X.Org Foundation と X11 の作者たち | MIT | [rgb.txt](https://gitlab.freedesktop.org/xorg/app/rgb)（craft-image-codecs） |
| Apple Lossless のデコーダー（Apple の参照実装を Rust に移して変えたもの） | Apple Inc. | Apache-2.0 | [alac](https://github.com/macosforge/alac)（craft-audio） |
| jpeg-encoder 0.7.1（JPEG の書き出し。Independent JPEG Group の成果に基づく部分がある） | Volker Ströbel、Thomas G. Lane、Guido Vollbeding、D. R. Commander | MIT AND IJG | [jpeg-encoder](https://crates.io/crates/jpeg-encoder) |

アイコンの組 Phosphor に Craft が描き足したものの中に、craft-libs が「Premiere Pro の形」「After Effects の形」にならったと書いている 22 の絵がある。
プログラムにはデータとして入るが、DiscCraft の画面には出さない（AGENTS.md のルール 2）: `sync-lock`、`mark-in`、`mark-out`、`insert-clip`、
`overwrite-clip`、`lift-clip`、`extract-clip`、`keyframe-linear`、`keyframe-bezier`、`keyframe-auto-bezier`、`keyframe-hold`、`keyframe-ease-in`、
`keyframe-ease-out`、`keyframe-easy-ease`、`key-linear`、`key-linear-filled`、`key-hold`、`key-bezier`、`key-auto-bezier`、`key-continuous-bezier`、
`key-ease-in`、`key-ease-out`。
