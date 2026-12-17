# S30: does one encoding preset give the same file on macOS and Windows?

2026-12-17. Synthetic clips only. Verdict: **missed on the first bar (the two files alike), which was the wrong question;
passed on the bar ruled the same day (each system against the source).**

**Bar:** five clips; sizes within 1 %; the two files' pictures alike, SSIM 0.999 or better.

**Setup:** macOS `tools/ffmpeg/build-macos-encode.sh` (new), Windows the pinned BtbN build; x264 `0480cb0` by pin on both (the
Windows library names only "core 165"), x265 `5143a2a0` on both. Clips: motion, fine grain, a fractal zoom, a dark gradient at
1080p, noise at UHD. x264 medium CRF 18 8-bit with 12 threads, x265 medium CRF 20 10-bit, `prores_ks` HQ. Both encoders were given
the same pixels, converted beforehand.

| Clip | Encoder | Size, Windows against macOS | macOS against Windows, SSIM | Against the source, macOS / Windows, SSIM |
|---|---|---|---|---|
| motion | x264 | +0.22 % | 0.9980 | 0.99762 / 0.99760 |
| grain | x264 | +0.03 % | 0.9628 | 0.94304 / 0.94305 |
| fractal | x264 | -0.01 % | 0.9940 | 0.99326 / 0.99326 |
| gradient | x264 | **+6.0 %** (0.3 MB files) | 0.9986 | 0.99767 / 0.99774 |
| UHD noise | x264 | +0.25 % | 0.9768 | 0.95495 / 0.95496 |
| motion | x265 | +0.02 % | 0.9997 | 0.99881 / 0.99881 |
| grain | x265 | 0 | 1, identical | 0.87550 / 0.87550 |
| fractal | x265 | -0.01 % | 0.9964 | 0.99564 / 0.99564 |
| gradient | x265 | +0.04 % | 1, identical | 0.99982 / 0.99982 |
| UHD noise | x265 | -0.14 % | 0.9989 | 0.95597 / 0.95597 |
| all five | ProRes `prores_ks` | 0 | 1, the same bits | |

**What was found**
1. FFmpeg's scaler turns 10 bits into 8 with different pixels on the two systems, on every clip. To 10 bits it is identical. An
   application that wants the same file must do that step itself.
2. x264 differs between the systems with the same pixels, with one thread too. It also differs on ONE machine when only the number of
   threads changes (macOS, 12 against 27: 0.9598 on the grain). The same machine with the same settings repeats itself exactly.
3. The two systems lie within 0.0001 SSIM and 0.16 dB of each other against the source.
4. The bar was the wrong question: two good encodes of noise differ from each other as much as each does from the source.

**Traps:** MKV rounds times to a millisecond, so FFmpeg's `ssim` pairs wrong frames at 23.976 and 29.97; number the frames
(`setpts=N*40`). The first reading here said 26 dB for that reason.

**The bar from here on** (the owner, 2026-12-17: "new bar is fine"): against the source, the systems within 0.001 SSIM and 0.3 dB; sizes within 1 % for files over 1 MB.
These numbers meet it: **PASSED on the new bar.**
