# disccraft-mpeg2venc

MPEG-2 ビデオ（ITU-T H.262 | ISO/IEC 13818-2）のエンコーダー: DVD のタイトルとメニュー（MP@ML、720 × 480 / 720 × 576）と、
MPEG-2 の Blu-ray の HD（MP@HL / MP@H-14: 1920 × 1080、1440 × 1080、1280 × 720）。I・P・B ピクチャ、フレームとフィールドの
ピクチャ、3:2 プルダウン、CBR・1 パスの VBR・2 パスの VBR。

- 資料:
  - ITU-T H.262（02/2012。ITU のサイトで無料で公開されている）: 6 章（ビットストリームの構文と意味。マクロブロックの層
    §6.2.5、§6.3.17）、7 章（復号の過程。イントラ DC の予測 §7.2.1、逆量子化 §7.4、動き補償 §7.6、スキップしたマクロ
    ブロック §7.6.6）、付属書 B（可変長符号の表 B.1〜B.15）、付属書 C（VBV）。
  - マクロブロックのモードを、それぞれの符号化の誤差（二乗誤差）とビット数の重み付きの和（J = D + λR）の小さいもので選ぶ
    こと（M6.1193）: G. J. Sullivan, T. Wiegand, "Rate-distortion optimization for video compression", IEEE Signal
    Processing Magazine, vol. 15, no. 6, pp. 74–90, 1998 年 11 月。T. Wiegand, M. Lightstone, D. Mukherjee,
    T. G. Campbell, S. K. Mitra, "Rate-distortion optimized mode selection for very low bit rate video coding and the
    emerging H.263 standard", IEEE Transactions on Circuits and Systems for Video Technology, vol. 6, no. 2,
    pp. 182–190, 1996 年 4 月。λ は量子化（トレリス）と同じもの（`trellis::lambda`）を使う。選ぶのは B ピクチャーの予測の
    向きとスキップ、P ピクチャーのイントラと、動いた予測の代わりのスキップ。スキップは、ブロックやマクロブロックの明るさが
    1 段以上ずれるときは選ばない（二乗誤差では軽くても、平らなところの段やフェードの遅れとして見える）。
  - CBR と 2 パスの 1 回目のレート制御（GOP のビットを、I・P・B のピクチャーの複雑さ（ビット × 量子化のスケール）で分けて
    目標にする）: MPEG-2 Test Model 5（ISO/IEC JTC1/SC29/WG11 93/400、1993 年 4 月）のレート制御の章。P と B を
    I のスケールの 1.25 倍と 1.75 倍（Test Model 5 の K_p、K_b）より細かくしない下限はこのエンコーダーのもので、
    M6.1200 から、CBR では使ったビットが平均より少ない間は外す（バッファーがいっぱいの間に使わなかったビットは失われる）。
- ほかのエンコーダー（ffmpeg、x264、mjpegtools など）のソースは読まない（AGENTS.md ルール 3）。ffmpeg は、できた
  ストリームをデコードして比べる外部オラクルとしてだけテストで使う（ルール 9）。
