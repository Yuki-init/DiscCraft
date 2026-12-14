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
