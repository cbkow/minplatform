#!/usr/bin/env python3
"""The transcoder's engine against FFmpeg's own program: every frame and every sample. Synthetic clips only, made here.
    python3 tools/mt-check/check.py FFMPEG_FOLDER MT_ENCODE WORK_FOLDER        (FFMPEG_FOLDER: the encoding build, with bin and lib)
"""
import array, hashlib, json, os, shutil, subprocess, sys; sys.stdout.reconfigure(encoding='utf-8')
FF, MT, W = (os.path.abspath(p) for p in sys.argv[1:4]); EXE = '.exe' if os.name == 'nt' else ''; MAC = sys.platform == 'darwin'
SRC, OUT = os.path.join(W, 'src'), os.path.join(W, 'out'); ENV = dict(os.environ)
if MAC: ENV['DYLD_LIBRARY_PATH'] = os.path.join(FF, 'lib')
else: ENV['PATH'] = os.path.join(FF, 'bin') + os.pathsep + ENV['PATH']
def ff(*a):
    r = subprocess.run([os.path.join(FF, 'bin', 'ffmpeg' + EXE), '-y', '-hide_banner', '-loglevel', 'error', *map(str, a)], capture_output=True)
    if r.returncode: raise SystemExit('ffmpeg: ' + r.stderr.decode()[:900])
    return r.stdout
def probe(p): return json.loads(subprocess.run([os.path.join(FF, 'bin', 'ffprobe' + EXE), '-v', 'error', '-show_streams', '-show_format', '-of', 'json', p], capture_output=True).stdout)
def mt(*a): r = subprocess.run([MT, *map(str, a)], capture_output=True, env=ENV, encoding='utf-8', errors='replace'); return r.returncode, r.stdout.strip(), r.stderr.strip()
TAG = ['-color_primaries', 'bt709', '-color_trc', 'bt709', '-colorspace', 'bt709', '-color_range', 'tv']
def pic(size, rate, secs, fmt='yuv422p10le'): return ['-f', 'lavfi', '-i', f'testsrc2=s={size}:r={rate}:d={secs},format={fmt},noise=alls=6:allf=t,setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709:range=tv']
def noise(secs): return ['-f', 'lavfi', '-i', f'anoisesrc=r=48000:a=0.4:d={secs}:seed=11[l];anoisesrc=r=48000:a=0.4:d={secs}:seed=23[r];[l][r]amerge,aformat=channel_layouts=stereo']   # aevalsrc's random() repeats itself: no use for finding a place
def snd(expr, secs, layout): return ['-f', 'lavfi', '-i', f'aevalsrc=exprs={expr}:c={layout}:s=48000:d={secs}']
KS = lambda p, f='yuv422p10le': ['-c:v', 'prores_ks', '-profile:v', p, '-vendor', 'apl0', '-pix_fmt', f, *TAG]
SINES = '|'.join(f'sin({f}*2*PI*t*(1+t/97))*{a}' for f, a in ((440, .9), (550, .9), (660, .9), (60, .9), (770, .9), (880, .9)))
def sources():
    os.makedirs(SRC, exist_ok=True); s = lambda n: os.path.join(SRC, n)
    def make(n, *a):
        if not os.path.exists(s(n)): ff(*a, s(n))
    make('hq2398.mov', *pic('1920x1080', '24000/1001', 10), *noise(10.01), *KS(3), '-c:a', 'pcm_s24le', '-timecode', '01:00:00:00', '-t', '10.01')
    make('std2997.mov', *pic('1280x720', '30000/1001', 8), *snd(SINES, 8.008, '5.1'), *noise(8.008), '-map', '0:v', '-map', '1:a', '-map', '2:a', *KS(2), '-c:a', 'pcm_s24le', '-timecode', '00:59:58;00')
    make('short_sound.mov', *pic('640x360', '25', 4), *noise(2), *KS(3), '-c:a', 'pcm_s16le')
    make('h264_25.mp4', *pic('1280x720', '25', 6, 'yuv420p'), *noise(6), '-c:v', 'libx264', '-crf', '12', '-pix_fmt', 'yuv420p', *TAG, '-c:a', 'aac', '-b:a', '256k')
    make('p4444_50.mov', *pic('640x360', '50', 4, 'yuv444p10le'), *KS(4, 'yuv444p10le'))
    make('hq2398.mkv', '-i', s('hq2398.mov'), '-map', '0:v', '-map', '0:a', '-c', 'copy'); make('float.mov', *pic('640x360', '24', 3), *noise(3), *KS(3), '-c:a', 'pcm_f32le')
    make('mono8.mov', *pic('640x360', '24', 2), *sum((snd(f'sin({200+100*i}*2*PI*t)*0.5', 2, 'mono') for i in range(8)), []), *sum((['-map', f'{i}'] for i in range(9)), []), *KS(3), '-c:a', 'pcm_s24le')
    make('dnx.mxf', *pic('1920x1080', '24000/1001', 3), *noise(3.003), '-c:v', 'dnxhd', '-profile:v', 'dnxhr_hqx', '-pix_fmt', 'yuv422p10le', *TAG, '-c:a', 'pcm_s24le', '-timecode', '10:00:00:00')
    make('phone.mp4', '-display_rotation:v:0', '-90', '-i', s('h264_25.mp4'), '-map', '0', '-c', 'copy')
    make('rgb.mov', *pic('640x360', '24', 2, 'gbrp10le'), '-c:v', 'ffv1', '-pix_fmt', 'gbrp10le'); make('wide_pixels.mov', *pic('720x576', '25', 2), '-vf', 'setsar=64/45', *KS(3))
    make('alpha.mov', *pic('640x360', '24', 2, 'yuva444p10le'), '-vf', "geq=lum='lum(X,Y)':cb='cb(X,Y)':cr='cr(X,Y)':a='if(lt(X,320),1023,0)'", *KS(4, 'yuva444p10le'))
    # pictures as they were drawn, in a file that says nothing about its colours
    make('untagged.mov', '-f', 'lavfi', '-i', 'testsrc2=s=1920x1080:r=24:d=1,format=yuv422p10le', '-c:v', 'v210'); make('light.mov', '-f', 'lavfi', '-i', 'testsrc2=s=1920x1080:r=24:d=1,format=yuv422p10le,noise=alls=4:allf=t', '-c:v', 'v210')
    if not os.path.exists(s('broken.mov')):
        # one frame's data overwritten in the middle
        b = bytearray(open(s('hq2398.mov'), 'rb').read()); p = [i for i in json.loads(subprocess.run([os.path.join(FF, 'bin', 'ffprobe' + EXE), '-v', 'error', '-select_streams', 'v', '-show_entries', 'packet=pos,size', '-of', 'json', s('hq2398.mov')], capture_output=True).stdout)['packets']][100]
        a = int(p['pos']); b[a:a + int(p['size'])] = bytes(int(p['size'])); open(s('broken.mov'), 'wb').write(b)
fails = 0
def say(name, good, note=''):
    global fails; fails += not good; print(('  ok    ' if good else '  WRONG ') + name + (f'   {note}' if note else ''))
def hashes(p, copy=False, fmt=None): return [l.split(',')[-1].strip() for l in ff('-i', p, '-map', '0:v:0', *(['-c', 'copy'] if copy else ['-pix_fmt', fmt] if fmt else []), '-fps_mode', 'passthrough', '-f', 'framemd5', '-').decode().splitlines() if l and l[0] != '#']
def pcm(p, track=0, fmt='s32le'): return ff('-i', p, '-map', f'0:a:{track}', '-c:a', 'pcm_' + fmt, '-f', fmt, '-')
def first(frames, rate, hz=48000): n, d = map(int, (rate.split('/') + ['1'])[:2]); return (2 * frames * d * hz + n) // (2 * n)
def make(title, src, delivery, way, a=None, b=None, head=0, tail=0, *extra):
    """a, b: first and last frame kept"""
    print(title); args = [f'head={head}', f'tail={tail}', *extra] + ([f'in={a}'] if a is not None else []) + ([f'out={b}'] if b is not None else [])
    r, o, e = mt('make', os.path.join(SRC, src), OUT, delivery, *args); say(f'made, {way}', r == 0 and f'\t{way}\t' in o, o.split('\t', 1)[-1].split('\n')[0] if r == 0 else e)
    return o.split('\t')[0] if r == 0 else None
def black(p, at):
    "exact black in the format's own numbers"
    for i in at:
        d = ff('-i', p, '-map', '0:v:0', '-vf', f'select=eq(n\\,{i})', '-fps_mode', 'passthrough', '-pix_fmt', 'yuv444p16le', '-f', 'rawvideo', '-'); v = array.array('H', d); n = len(v) // 3
        if not n or set(v[:n]) != {4096} or set(v[n:]) != {32768}: return False
    return True
def black_off(p, at, bits):
    "how far from black, in the format's own steps, and how much of the picture"
    worst, share = 0, 0.0
    for i in at:
        d = ff('-i', p, '-map', '0:v:0', '-vf', f'select=eq(n\\,{i})', '-fps_mode', 'passthrough', '-pix_fmt', 'yuv444p16le', '-f', 'rawvideo', '-'); v = array.array('H', d); n = len(v) // 3; k = 1 << (16 - bits)
        off = [abs(x - 4096) for x in v[:n]] + [abs(x - 32768) for x in v[n:]]; worst = max(worst, max(off) / k); share = max(share, sum(1 for x in off[:n] if x) / n)
    return worst, share
def drawn(src, out, frames=2):
    "dB between the numbers in two files, as they are stored. (FFmpeg's own comparison converts colours when one file names its matrix and the other does not: 34 dB where this says 81.)"
    a, b = (array.array('H', ff('-i', p, '-map', '0:v:0', '-frames:v', frames, '-f', 'rawvideo', '-')) for p in (src, out)); assert len(a) == len(b) and len(a), (len(a), len(b))
    m = sum((x - y) * (x - y) for x, y in zip(a[::5], b[::5])) / len(a[::5]); return 99.0 if m == 0 else 10 * __import__('math').log10(1023 * 1023 / m)
def sound(src, out, a, n, head, tail, rate, track=0, otrack=0):
    if not out: return
    x, y = pcm(src, track), pcm(out, otrack); st = [s for s in probe(out)['streams'] if s['codec_type'] == 'audio'][otrack]; k = 4 * st['channels']
    H, P0, T = first(head, rate), first(a, rate), first(head + n + tail, rate); E = first(head + n, rate); want = x[P0 * k:(P0 + E - H) * k]
    # the same samples one frame off must not pass, or the test is worth nothing
    say('sound: the clip can tell one sample from the next', want[k:k + 4000] not in (want[:4000],) and x.count(want[4000:4400]) == 1)
    say('sound: the same samples, silence around them', len(y) == T * k and y[H * k:H * k + len(want)] == want and not any(y[:H * k]) and not any(y[H * k + len(want):]), f"{len(y)//k} samples, {st['codec_name']}")
def tc(p): return next((s['tags']['timecode'] for s in probe(p)['streams'] if 'timecode' in s.get('tags', {})), None)
def video(p): return next(s for s in probe(p)['streams'] if s['codec_type'] == 'video')

def main():
    sources(); shutil.rmtree(OUT, ignore_errors=True); os.makedirs(OUT); s = lambda n: os.path.join(SRC, n)
    for title, src, d, rate, a, b, h, t, code in (('COPY, whole file', 'hq2398.mov', 'prores-422hq', '24000/1001', 0, 239, 0, 0, '01:00:00:00'), ('COPY, trimmed, black at both ends', 'hq2398.mov', 'prores-422hq', '24000/1001', 37, 200, 48, 4, '00:59:59:13'),
            ('COPY out of a Matroska file', 'hq2398.mkv', 'prores-422hq', '24000/1001', 37, 200, 0, 2, None), ('COPY, sound shorter than the picture', 'short_sound.mov', 'prores-422hq', '25', 10, 99, 0, 3, None)):
        p = make(title, src, d, 'Copy', a, b, h, t)
        if not p: continue
        x, y = hashes(s(src), True)[a:b + 1], hashes(p, True); say('program: the same bytes, frame for frame', y[h:h + len(x)] == x and len(y) == h + len(x) + t, f'{len(x)} frames')
        if h or t: say('black is exact', black(p, [i for i in ([0, h - 1] if h else []) + ([h + len(x), h + len(x) + t - 1] if t else [])]))
        sound(s(src), p, a, len(x), h, t, rate)
        if code: say('timecode', tc(p) == code, str(tc(p)))
        v = video(p); say('rate and tags', v['r_frame_rate'] == v['avg_frame_rate'] and v['r_frame_rate'].split('/1')[0] == rate.split('/1')[0] and (v.get('color_primaries'), v.get('color_space')) == ('bt709', 'bt709'), f"{v['r_frame_rate']} {v['codec_tag_string']}")
    print('A repeat'); r, o, e = mt('make', s('hq2398.mov'), OUT, 'prores-422hq', 'in=0', 'out=5'); r2, o2, _ = mt('make', s('hq2398.mov'), OUT, 'prores-422hq', 'in=0', 'out=5'); n = [os.path.basename(x.split('\t')[0]) for x in (o, o2)]; say('numbered on, nothing overwritten', n == ['hq2398_ProRes 422 HQ_v004.mov', 'hq2398_ProRes 422 HQ_v005.mov'] or n == ['hq2398_ProRes 422 HQ_v003.mov', 'hq2398_ProRes 422 HQ_v004.mov'], ', '.join(n))

    p = make('STRAIGHT: ProRes 422 to HQ, drop-frame, 5.1 and stereo', 'std2997.mov', 'prores-422hq', 'Straight', 30, 209, 60, 2)
    if p:
        sound(s('std2997.mov'), p, 30, 180, 60, 2, '30000/1001', 0, 0); sound(s('std2997.mov'), p, 30, 180, 60, 2, '30000/1001', 1, 1); say('timecode', tc(p) == '00:59:57;00', str(tc(p))); say('black is exact', black(p, [0, 59, 240, 241])); near(s('std2997.mov'), p, 30, 180, 60, 45)
    p = make('STRAIGHT: H.264 to H.264, AAC', 'h264_25.mp4', 'h264', 'Straight', 33, 120, 10, 3)
    if p: near(s('h264_25.mp4'), p, 33, 88, 10, 40); say('black is exact', black(p, [0, 9, 98, 100])); lag(s('h264_25.mp4'), p, 33, 10, '25'); v = video(p); say('frames', int(v['nb_frames']) == 101, v['nb_frames'])
    p = make('STRAIGHT: ProRes to HEVC 10-bit', 'hq2398.mov', 'hevc-10', 'Straight', 100, 147, 0, 4)
    if p: near(s('hq2398.mov'), p, 100, 48, 0, 36); v = video(p); say('10 bits, as Apple wants it named', v['pix_fmt'] == 'yuv420p10le' and v['codec_tag_string'] == 'hvc1'); lag(s('hq2398.mov'), p, 100, 0, '24000/1001')
    p = make('STRAIGHT: MXF', 'dnx.mxf', 'prores-422hq', 'Straight', 5, 60, 0, 1)
    if p: near(s('dnx.mxf'), p, 5, 56, 0, 42); sound(s('dnx.mxf'), p, 5, 56, 0, 1, '24000/1001'); say('timecode', tc(p) == '10:00:00:05', str(tc(p)))
    p = make('COPY: 4444, no sound', 'p4444_50.mov', 'prores-4444', 'Copy', 20, 119, 2, 2)
    if p: say('no sound track', all(x['codec_type'] != 'audio' for x in probe(p)['streams']))
    p = make('STRAIGHT: 422 to 4444', 'hq2398.mov', 'prores-4444', 'Straight', 10, 40, 1, 1)
    if p: near(s('hq2398.mov'), p, 10, 31, 1, 42); say('black is exact', black(p, [0, 32]))
    p = make('Floating-point sound', 'float.mov', 'prores-422hq', 'Copy', 3, 60, 1, 1)
    if p: x, y = pcm(s('float.mov'), 0, 'f32le'), pcm(p, 0, 'f32le'); say('the same floats', y[2000 * 8:2000 * 8 + 58 * 2000 * 8] == x[6000 * 8:6000 * 8 + 58 * 2000 * 8] and len(y) == 60 * 2000 * 8)

    p = make('SOUND: stereo out of 5.1 + stereo', 'std2997.mov', 'prores-422hq', 'Straight', 0, 59, 0, 0, 'sound=stereo')
    if p: sound(s('std2997.mov'), p, 0, 60, 0, 0, '30000/1001', 1, 0); say('one track', sum(x['codec_type'] == 'audio' for x in probe(p)['streams']) == 1)
    p = make('SOUND: 5.1 mixed down, too loud as it is', 'std2997.mov', 'prores-422hq', 'Straight', 0, 89, 0, 0, 'sound=mix')
    if p:
        x = array.array('i', pcm(s('std2997.mov'), 0)); y = array.array('i', pcm(p, 0)); n = len(y) // 2; k = .5 ** .5; big = 2. ** 31
        want = [((x[6*i] + k * x[6*i+2] + k * x[6*i+4]) / big, (x[6*i+1] + k * x[6*i+2] + k * x[6*i+5]) / big) for i in range(n)]; g = .999 / max(max(abs(l), abs(r)) for l, r in want)
        worst = max(max(abs(l * g - y[2*i] / big), abs(r * g - y[2*i+1] / big)) for i, (l, r) in enumerate(want)); say('the right sum, lowered as a whole, never clipped', worst < 3e-7, f'gain {g:.3f}, off by at most {worst:.1e}')
    LZ = 'flags=lanczos+accurate_rnd+full_chroma_int'; BT = ':in_color_matrix=bt709:out_color_matrix=bt709:out_range=tv'
    for title, src, d, ref, a, n, h, t, least, extra in (
            ('CARD: ProRes to H.264, same size', 'hq2398.mov', 'h264', 'null', 12, 40, 0, 2, 36.5, []), ('CARD: the same without dithering', 'hq2398.mov', 'h264', 'null', 12, 40, 0, 2, 36.5, ['dither=0']),
            ('CARD: 16x9 into 9x16, with black', 'hq2398.mov', 'social-9x16', f'scale=1080:608:{LZ},pad=1080:1920:0:656', 37, 60, 24, 2, 36, []), ('CARD: into 1x1', 'hq2398.mov', 'social-1x1', f'scale=1080:608:{LZ},pad=1080:1080:0:236', 0, 30, 0, 0, 36, []),
            ('CARD: a small file made larger', 'h264_25.mp4', 'social-16x9', f'scale=1920:1080:{LZ}', 20, 40, 5, 1, 36, []), ('CARD: a phone held upright', 'phone.mp4', 'social-9x16', f'scale=1080:1920:{LZ}', 3, 30, 0, 1, 34, []),
            ('CARD: wide pixels', 'wide_pixels.mov', 'prores-422hq', f'scale=1024:576:{LZ},setsar=1', 2, 30, 1, 1, 42, []), ('CARD: RGB', 'rgb.mov', 'prores-4444', f'scale={LZ}{BT},format=yuv444p10le', 2, 30, 1, 1, 42, []),
            ('CARD: ProRes to a smaller ProRes', 'hq2398.mov', 'prores-422hq', f'scale=1280:720:{LZ}', 2, 60, 0, 1, 40, ['size=1280x720']), ('CARD: Rec.709 color preset, which changes next to nothing', 'hq2398.mov', 'prores-422hq', 'null', 5, 30, 0, 1, 36, ['color=Rec.709 video'])):
        p = make(title, src, d, 'Card', a, a + n - 1, h, t, *extra)
        if not p: continue
        near(s(src), p, a, n, h, least, ref); v = video(p); say('frames and tags', int(v['nb_frames']) == h + n + t and v.get('color_space') == 'bt709' and v.get('color_range') == 'tv' and v.get('sample_aspect_ratio', '1:1') == '1:1', f"{v['width']}x{v['height']} {v['pix_fmt']} {v['nb_frames']}")
        if h or t: say('black is exact', black(p, [i for i in ([0, h - 1] if h else []) + ([h + n, h + n + t - 1] if t else [])]))
        if 'pad=' in ref: bars(s(src), p, a, n, ref)
        if src in ('hq2398.mov',) and d.startswith('prores'): sound(s(src), p, a, n, h, t, '24000/1001')
    p = make('CARD: alpha over black', 'alpha.mov', 'h264', 'Card', 0, 20, 0, 0)
    if p: d = ff('-i', p, '-frames:v', 1, '-vf', 'crop=300:360:340:0,format=gray', '-f', 'rawvideo', '-'); say('the clear half is black', set(d) <= {0, 1}, str(sorted(set(d))))
    print('ALPHA'); s4 = s('alpha.mov'); solid = lambda p, x: (lambda d: (min(d), max(d)))(ff('-i', p, '-map', '0:v:0', '-frames:v', 1, '-vf', f'alphaextract,crop=120:200:{x}:80,format=gray', '-f', 'rawvideo', '-'))
    r, o, e = mt('make', s4, OUT, 'prores-4444', 'alpha=flatten', 'out=20'); p = o.split('\t')[0]; say('4444, flattened', r == 0 and '\tCard\t' in o and 'a' not in video(p)['pix_fmt'].replace('yuv', ''), e or video(p)['pix_fmt'])
    if r == 0: d = ff('-i', p, '-frames:v', 1, '-vf', 'crop=300:360:340:0,format=gray', '-f', 'rawvideo', '-'); say('the clear half is black', max(d) <= 1)
    r, o, e = mt('make', s4, OUT, 'prores-4444', 'size=480x270', 'out=20'); p = o.split('\t')[0]; say('4444, kept through another size', r == 0 and solid(p, 20) == (255, 255) and solid(p, 300) == (0, 0), e)
    r, o, e = mt('make', s4, OUT, 'hevc-10', 'alpha=keep', 'out=20', 'head=2', 'tail=1')
    if MAC:
        p = o.split('\t')[0]; say('HEVC, kept', r == 0 and 'hevc_videotoolbox' in o and len(hashes(p, True)) == 24 and solid(p, 20)[0] >= 250, e); w = ff('-i', p, '-vf', r'select=eq(n\,5),alphaextract,crop=120:200:500:80,format=gray', '-frames:v', 1, '-f', 'rawvideo', '-') if r == 0 else b'x'; say('HEVC, clear is clear', max(w) <= 2)
        if r == 0: d = ff('-i', p, '-vf', r'select=eq(n\,5),format=yuv420p,crop=200:200:400:80,format=gray', '-frames:v', 1, '-f', 'rawvideo', '-'); say('its colors are multiplied', max(d) <= 2, str(max(d)))
        r, o, e = mt('make', s('hq2398.mov'), OUT, 'hevc-10', 'alpha=keep', 'out=9'); say('a file without alpha is made as ever', r == 0 and 'libx265' in o, e)
    else: say('HEVC with alpha: refused in words', r != 0 and 'Mac' in e, e)
    print('A SIZE')
    for d, ending in (('h264', '.mp4'), ('hevc-10', '.mp4')):
        for most, args in ((40, []), (4, ['head=12', 'tail=2']), (1.5, ['in=24', 'out=143'])):
            r, o, e = mt('make', s('hq2398.mov'), OUT, d, f'most={most}', *args); p = o.split('\t')[0]; n = os.path.getsize(p) if r == 0 else 0; want = 254 if 'head=12' in args else 120 if args else 240
            say(f'{d}, at most {most} MB', r == 0 and n <= most * 1e6 and len(hashes(p, True)) == want, f'{n / 1e6:.2f} MB' if r == 0 else e)
            if r == 0 and args[:1] == ['head=12']: say('black is exact', black(p, [0, 11, 252, 253])); near(s('hq2398.mov'), p, 0, 240, 12, 24); lag(s('hq2398.mov'), p, 0, 12, '24000/1001')
    r, o, e = mt('make', s('hq2398.mov'), OUT, 'h264', 'most=0.1'); say('a size nobody can reach: told, and nothing left', r != 0 and 'MB' in e, e)
    if MAC: r, o, e = mt('make', s4, OUT, 'hevc-10', 'alpha=keep', 'most=0.15'); p = o.split('\t')[0]; say("with alpha, Apple's encoder", r != 0 and 'MB' in e or os.path.getsize(p) <= 150000, e or f'{os.path.getsize(p) / 1e6:.3f} MB')
    experts(s)
    # the LUT's path goes into FFmpeg's filter without its drive: a colon would end the filter's words
    print('COLOR'); cube = os.path.join(W, 'look.cube'); n = 17
    with open(cube, 'w') as f: f.write(f'LUT_3D_SIZE {n}\n' + ''.join('%.6f %.6f %.6f\n' % (b / (n - 1) * 0.8 + 0.1, (g / (n - 1)) ** 1.2, r / (n - 1) * 0.6 + 0.2) for b in range(n) for g in range(n) for r in range(n)))
    named = os.path.splitdrive(cube)[1].replace('\\', '/'); hq = s('hq2398.mov')
    p = make('a LUT alone', 'hq2398.mov', 'prores-422hq', 'Card', 10, 33, 0, 0, f'lut={cube}'); near(hq, p, 10, 24, 0, 38, f"format=gbrp16le,lut3d=file='{named}':interp=tetrahedral")
    if p: v = video(p); say('tagged Rec.709', (v.get('color_primaries'), v.get('color_transfer'), v.get('color_space')) == ('bt709', 'bt709', 'bt709'), str((v.get('color_primaries'), v.get('color_transfer'))))
    p = make('a LUT, in a delivery that leaves the color', 'hq2398.mov', 'prores-422hq', 'Copy', 10, 33, 0, 0, f'lut={cube}', 'leave=1')
    if p: say('the frames are the file\'s own', hashes(p, True) == hashes(hq, True)[10:34])
    p = make('a LUT with black, H.264', 'hq2398.mov', 'h264', 'Card', 10, 33, 3, 2, f'lut={cube}'); near(hq, p, 10, 24, 3, 30, f"format=gbrp16le,lut3d=file='{named}':interp=tetrahedral")
    if p: say('the black is exact black, without the LUT', black(p, [0, 1, 2, 27, 28]))
    make('a color that comes with the application', 'hq2398.mov', 'prores-422hq', 'Card', 0, 11, 0, 0, 'color=Apple Log')
    a = make('OCIO, a view for an SDR screen', 'hq2398.mov', 'prores-4444', 'Card', 0, 11, 0, 0, 'ocio=ACES_2.0|ACEScct|ACES 2.0 - SDR 100 nits (Rec.709)'); ha = hashes(a) if a else []
    b = make('OCIO, a view for an HDR screen', 'hq2398.mov', 'prores-4444', 'Card', 0, 11, 0, 0, 'ocio=ACES_2.0|ACEScct|ACES 2.0 - HDR 1000 nits (Rec.2020)')
    if a and b: say('made at its SDR twin: the same frames', hashes(b) == ha and len(ha) == 12)
    r, o, e = mt('make', hq, OUT, 'prores-422hq', 'lut=' + os.path.join(W, 'gone.cube')); say('a LUT that is not there: told', r != 0 and 'LUT is not there' in e, e)
    r, o, e = mt('make', hq, OUT, 'prores-422hq', 'ocio=ACES_2.0|ACEScct|No such view'); say('a view the config does not have: told', r != 0 and 'OCIO' in e, e)
    # ProRes against the pictures as drawn: Apple's encoder, or FFmpeg's at the step we choose for each frame (Apple's sizes)
    print('PRORES, AGAINST THE DRAWN PICTURE')
    for name, least in (('untagged.mov', 70), ('light.mov', 45)):
        p = make(f'{name}: no colour tags in the file', name, 'prores-422hq', 'Straight')
        if p: x = drawn(s(name), p); say('the numbers are the file\'s, as close as Apple\'s ProRes keeps them', x >= least, f'{x:.1f} dB')
        if p: z = [int(x) for x in subprocess.run([os.path.join(FF, 'bin', 'ffprobe' + EXE), '-v', 'error', '-select_streams', 'v', '-show_entries', 'packet=size', '-of', 'csv=p=0', p], capture_output=True, text=True).stdout.split()]; say('no frame larger than Apple\'s largest', max(z) <= 946_000, f'largest {max(z)}, all {sum(z) / 1e6:.1f} MB')
    print('FASTER'); own = 'videotoolbox' if MAC else 'd3d12va'
    for d, way, least in (('h264', 'Card', 30), ('hevc-10', 'Straight', 30)):
        r, o, e = mt('make', hq, OUT, d, 'faster=1', 'in=10', 'out=57'); p = o.split('\t')[0] if r == 0 else None; say(f'{d}: by the computer\'s own encoder', r == 0 and own in o, o.split('\t', 1)[-1].split('\n')[0] if r == 0 else e)
        near(hq, p, 10, 48, 0, least)
        if p: v = video(p); say('frames counted, tagged as the file', int(v['nb_frames']) == 48 and v.get('color_space') == 'bt709' and (d == 'h264' or v['codec_tag_string'] == 'hvc1'), f"{v['nb_frames']} {v['codec_tag_string']} {v.get('pix_fmt')}")
        p = make(f'{d}, faster, with black', 'hq2398.mov', d, way, 10, 33, 3, 2, 'faster=1'); near(hq, p, 10, 24, 3, least)
        # a computer's own encoder is not exact on black: one step of 8 bits in places, on both systems (told in the window)
        if p: w, part = black_off(p, [0, 1, 2, 27, 28], 8 if d == 'h264' else 10); say('the black is black to one step of 8 bits', w <= (1 if d == 'h264' else 4), f'{w:g} of the format\'s steps at the most, on {part * 100:.2f} % of the picture')
        r, o, e = mt('make', hq, OUT, d, 'faster=1', 'most=4'); p = o.split('\t')[0] if r == 0 else None; n = os.path.getsize(p) if p else 0; say(f'{d}, faster, under 4 MB', 0 < n <= 4_000_000, f'{n / 1e6:.2f} MB' if p else e)
    print('REFUSED IN WORDS'); r, o, e = mt('make', s('mono8.mov'), OUT, 'prores-422hq', 'sound=stereo'); say('eight tracks without names: asks', r != 0 and 'Pick' in e, e)
    r, o, e = mt('make', s('broken.mov'), OUT, 'h264', 'in=90', 'out=110'); say('a damaged frame, on the way to the card', r != 0 and 'Frame 100' in e, e)
    r, o, e = mt('make', s('broken.mov'), OUT, 'prores-422hq'); say('a damaged frame, in a copy', r != 0 and 'Frame 100' in e, e)
    r, o, e = mt('make', s('broken.mov'), OUT, 'hevc-10', 'in=90', 'out=110'); say('a damaged frame', r != 0 and 'Frame 100' in e, e)
    r, o, e = mt('make', s('broken.mov'), OUT, 'hevc-10', 'in=101', 'out=110'); say('the damage is outside the trim: made', r == 0, e)
    r, o, e = mt('make', s('hq2398.mov'), OUT, 'prores-422hq', 'in=5', 'out=999'); say('a trim outside the file', r != 0 and 'in and out' in e, e)
    left = [f for f in os.listdir(OUT) if f.startswith('.mt-')]; say('no working files left', not left, str(left or ''))
    print(f'\n{fails} wrong' if fails else '\nall good'); sys.exit(bool(fails))
def near(src, out, a, n, head, least, ref='null'):
    if not out: return
    # `least` is for the place, not for the quality: 4:2:2 to 4:4:4 and back alone is 45.2 dB here, and prores_ks is below Apple's
    "right frames, in the right place: each is close to its source, and less so to the source's next one"
    def psnr(shift): return ff_psnr(src, out, a + shift, n - 1, head, ref)
    x, y = psnr(0), psnr(1); say('frames in their places, close to the source', x >= least and x > y + 3, f'worst frame {x:.1f} dB; one frame off it would be {y:.1f}')
def only_notes(f):
    "x264 on Windows keeps its notes open when it refuses to start; the window's queue clears them when the worker is gone"
    d = os.path.join(__import__('tempfile').gettempdir(), f); return bool(EXE) and os.path.isdir(d) and os.listdir(d) == ['pass.mbtree']
def own_settings(D, src, name, ending, text, *args, source=None):
    f = os.path.join(D, name + '.json'); r, o, e = mt('settings', f, ending, text); r, o, e = mt('make', source or src, OUT, f, *args); return (o.split('\t')[0] if r == 0 else None), e
def experts(s):
    "what people who know FFmpeg write: options, pasted lines, commands of their own"
    D = os.path.join(W, 'deliveries'); os.makedirs(D, exist_ok=True); ENV['MT_FFMPEG'] = os.path.join(FF, 'bin', 'ffmpeg' + EXE); src = s('hq2398.mov')
    def own(kind, name, text, *args):
        f = os.path.join(D, name + '.json'); r, o, e = mt(kind, f, text)
        if r: return None, e, o
        r, o2, e = mt('make', src, OUT, f, *args); return (o2.split('\t')[0] if r == 0 else None), e, o
    rate = lambda p: sum(int(x['size']) for x in json.loads(subprocess.run([os.path.join(FF, 'bin', 'ffprobe' + EXE), '-v', 'error', '-select_streams', 'v', '-show_entries', 'packet=size', '-of', 'json', p], capture_output=True).stdout)['packets']) * 8 / 1e6 / float(video(p)['duration'] if 'duration' in video(p) else 10.01)
    print('EXPERTS')
    p, e, _ = own('paste', 'bitrate', 'ffmpeg -i x.mov -c:v libx264 -b:v 8M -maxrate 12M -preset fast -b:a 256k out.mp4'); say('a bitrate is kept to', p and 6.5 < rate(p) < 9.5, f'{rate(p):.1f} Mb/s' if p else e); a = p and [x for x in probe(p)['streams'] if x['codec_type'] == 'audio'][0]; say("the sound's bitrate", a and 200e3 < int(a['bit_rate']) < 290e3, a and a['bit_rate'])
    p, e, _ = own('paste', 'x264', 'ffmpeg -i x.mov -c:v libx264 -crf 22 -tune grain -x264-params keyint=12:bframes=0 -pix_fmt yuv422p10le out.mov', 'out=59'); t = open(p, 'rb').read() if p else b''; v = video(p) if p else {}
    say('its options reach the encoder', b'keyint=12' in t and b'bframes=0' in t and b'crf=22' in t, e); say('the pixels asked for, in the file asked for', v.get('pix_fmt') == 'yuv422p10le' and p.endswith('.mov'), v.get('pix_fmt')); near(src, p, 0, 60, 0, 34)
    p, e, _ = own('paste', 'x265', 'ffmpeg -i x.mov -c:v libx265 -crf 24 -preset fast -x265-params keyint=24:no-sao=1:log-level=error out.mkv', 'in=10', 'out=49', 'head=5', 'tail=2'); say('HEVC in a Matroska file, with black', p and p.endswith('.mkv') and len(hashes(p, True)) == 47 and black(p, [0, 4, 46]) , e); near(src, p, 10, 40, 5, 32); sound(src, p, 10, 40, 5, 2, '24000/1001')
    for name, line, codec in (('dnx', 'ffmpeg -i x.mov -c:v dnxhd -profile:v dnxhr_hqx -pix_fmt yuv422p10le out.mov', 'dnxhd'), ('dnxmxf', 'ffmpeg -i x.mov -c:v dnxhd -profile:v dnxhr_hq -pix_fmt yuv422p out.mxf', 'dnxhd'), ('ffv1', 'ffmpeg -i x.mov -c:v ffv1 -pix_fmt yuv422p10le out.mkv', 'ffv1')):
        p, e, _ = own('paste', name, line, 'in=5', 'out=44', 'head=2', 'tail=1'); say(f'another encoder: {name}', p and video(p)['codec_name'] == codec and len(hashes(p, True)) == 43, e)
        if p: near(src, p, 5, 40, 2, 40); sound(src, p, 5, 40, 2, 1, '24000/1001')
        if p and name == 'ffv1': say('lossless is lossless', hashes(src, fmt='yuv422p10le')[5:45] == hashes(p, fmt='yuv422p10le')[2:42])
    p, e, _ = own('command', 'filters', 'ffmpeg -ss {start} -i {input} -t {duration} -vf "hue=s=0,scale=960:-2" -c:v libx264 -crf 18 -c:a aac out.mp4', 'in=48', 'out=95'); say('a command with filters, and the trim in its places', p and len(hashes(p, True)) == 48 and video(p)['width'] == 960, e)
    p, e, _ = own('command', 'twopass', 'ffmpeg -i {input} -an -c:v libx264 -b:v 4M -pass 1 -passlogfile {temp}/p -f null ' + ('NUL' if EXE else '/dev/null') + '\nffmpeg -i {input} -c:v libx264 -b:v 4M -pass 2 -passlogfile {temp}/p -c:a aac out.mp4'); say('two passes, two lines', p and 3.4 < rate(p) < 4.6, f'{rate(p):.2f} Mb/s' if p else e)
    p, e, _ = own('command', 'gif', 'ffmpeg -i {input} -t 1 -vf "fps=12,scale=320:-2" out.gif'); say('a kind of file the application does not make', p and p.endswith('.gif'), e)
    nuts = lambda name, ending, text, *args, **k: own_settings(D, src, name, ending, text, *args, **k); fv = ('-c:v ffv1 -pix_fmt yuv422p10le', 'mkv')
    for title, args, n, h, t in (('SETTINGS: FFmpeg reads the file', ['in=48', 'out=95'], 48, 0, 0), ('SETTINGS: the program is handed on, with black', ['in=48', 'out=95', 'head=10', 'tail=3'], 48, 10, 3)):
        print(title); p, e = nuts('lossless', fv[1], fv[0], *args); say('the same frames', p and hashes(src, fmt='yuv422p10le')[48:96] == hashes(p, fmt='yuv422p10le')[h:h + 48] and len(hashes(p, True)) == h + n + t, e)
        if p: sound(src, p, 48, n, h, t, '24000/1001'); v = video(p); say('rate and tags', v['r_frame_rate'] == '24000/1001' and (v.get('color_space'), v.get('color_primaries'), v.get('color_transfer'), v.get('color_range')) == ('bt709', 'bt709', 'bt709', 'tv'), f"{v['r_frame_rate']} {v.get('color_space')}")
        if p and h: say('black is exact', black(p, [0, 9, 58, 60]))
    p, e = nuts('tc', 'mov', '-c:v libx264 -crf 12 -pix_fmt yuv422p10le', 'in=37', 'out=60', 'head=48', 'tail=1'); say('timecode', p and tc(p) == '00:59:59:13', str(p and tc(p)) + e)
    p, e = nuts('bars', 'mp4', '-c:v libx264 -crf 14 -pix_fmt yuv420p', 'in=5', 'out=34', 'head=2', 'size=1080x1920'); say('a size, with bars', p and (video(p)['width'], video(p)['height']) == (1080, 1920), e)
    if p: near(src, p, 5, 30, 2, 34, 'scale=1080:608:flags=lanczos+accurate_rnd+full_chroma_int,pad=1080:1920:0:656')
    p, e = nuts('tracks', 'mov', '-c:v prores_ks -profile:v 3', 'in=30', 'out=209', 'head=2', source=s('std2997.mov')); say('every sound track', p and [x['channels'] for x in probe(p)['streams'] if x['codec_type'] == 'audio'] == [6, 2], e)
    if p: sound(s('std2997.mov'), p, 30, 180, 2, 0, '30000/1001', 0, 0); sound(s('std2997.mov'), p, 30, 180, 2, 0, '30000/1001', 1, 1)
    p, e = nuts('tracks2', 'mov', '-c:v prores_ks -profile:v 3', 'in=30', 'out=209', source=s('std2997.mov'))
    if p: sound(s('std2997.mov'), p, 30, 180, 0, 0, '30000/1001', 0, 0); sound(s('std2997.mov'), p, 30, 180, 0, 0, '30000/1001', 1, 1)
    for f in ('alpha.mov', 'rgb.mov', 'h264_25.mp4', 'dnx.mxf', 'phone.mp4', 'wide_pixels.mov', 'mono8.mov', 'float.mov', 'short_sound.mov'): p, e = nuts('any', 'mov', '-c:v libx264 -crf 14', 'in=2', 'out=20', 'head=2', source=s(f)); say(f'handed on: {f}', p and len(hashes(p, True)) == 21, e)
    p, e = nuts('early', 'mp4', '-c:v libx264 -t 1', 'head=4'); say('settings that end before the program does', p and len(hashes(p, True)) == 24, e)
    p, e = nuts('copy', 'mov', '-c copy', 'in=48', 'out=95'); say('a copy, cut', p and hashes(src, True)[48:96] == hashes(p, True), e)
    for name, text, word, args in (('copyblack', '-c copy', 'copy the picture', ['head=3']), ('filter', '-vf nosuchfilter=1', 'nosuchfilter', ['head=3']), ('alone', '-crf 3 out.mp4', 'stands alone', [])): p, e = nuts(name, 'mp4', text, *args); say(f'refused in words: {name}', p is None and word in e, e)
    for name, kind, text, word in (('tune', 'paste', 'ffmpeg -i a.mov -c:v libx264 -tune flim out.mp4', 'option'), ('unknown', 'paste', 'ffmpeg -i a.mov -c:v libx264 -nonsense 4 out.mp4', '-nonsense'), ('noenc', 'paste', 'ffmpeg -i a.mov -c:v nosuch out.mkv', 'nosuch'), ('badcmd', 'command', 'ffmpeg -i {input} -vf nosuchfilter=1 out.mp4', 'nosuchfilter'), ('empty', 'command', 'ffmpeg -i {input} -ss 500 -c copy out.mov', 'empty')):
        p, e, o = own(kind, name, text); say(f'refused in words: {name}', p is None and word in e and len(e) > 10, e)
    say('no files of its own left behind', not [f for f in os.listdir(__import__('tempfile').gettempdir()) if f.startswith('minTranscode-') and not only_notes(f)])

def stain(p, w, h, y):
    "how far the bars are from black: more than eight rows from the picture, and next to it (H.264 codes those rows together with the picture)"
    d = ff('-i', p, '-f', 'rawvideo', '-pix_fmt', 'yuv420p', '-'); size = w * h * 3 // 2; far = close = 0
    for f in range(len(d) // size):
        for at, pw, ph, e, v in ((0, w, h, y, 16), (w * h, w // 2, h // 2, y // 2, 128), (w * h * 5 // 4, w // 2, h // 2, y // 2, 128)):
            k = d[f * size + at:f * size + at + pw * ph]; n = 8; off = lambda q: max(abs(c - v) for c in set(q))
            far = max(far, off(k[:(e - n) * pw] + k[(ph - e + n) * pw:])); close = max(close, off(k[(e - n) * pw:e * pw] + k[(ph - e) * pw:(ph - e + n) * pw]))
    return far, close
def bars(src, p, a, n, ref):
    w, h, x, y = map(int, ref.split('pad=')[1].split(':')); own = os.path.join(W, 'own.mp4')
    ff('-i', src, '-an', '-vf', f'trim=start_frame={a}:end_frame={a+n},{ref}', '-c:v', 'libx264', '-preset', 'medium', '-crf', 18, '-pix_fmt', 'yuv420p', own)
    (far, close), (_, theirs) = stain(p, w, h, y), stain(own, w, h, y); os.remove(own)
    say('the bars are exact black; next to the picture as good as in a file of FFmpeg\'s own', far == 0 and close <= theirs + 3, f'off by {close} there, theirs by {theirs}')
def ff_psnr(src, out, a, n, head, ref='null'):
    f = lambda i, first: f'[{i}:v]settb=1/1000,setpts=N*40,select=between(n\\,{first}\\,{first+n-1}),setpts=N*40,{ref if i == 0 else "null"},format=yuv422p10le'
    log = ff('-i', src, '-i', out, '-lavfi', f"{f(0, a)}[x];{f(1, head)}[y];[x][y]psnr=stats_file=-", '-f', 'null', '-').decode(); v = [float(l.split('psnr_avg:')[1].split()[0]) for l in log.splitlines() if 'psnr_avg:' in l]; assert len(v) == n, (len(v), n); return min(v)
def lag(src, out, a, head, rate):
    "compressed sound: where it sits, to the sample"
    x, y = (array.array('f', pcm(p, 0, 'f32le'))[::2] for p in (src, out)); P0, H = first(a, rate), first(head, rate); N = 4000; at = 20000; w = x[P0 + at:P0 + at + N]
    best = max(range(-1200, 1201), key=lambda d: sum(p * q for p, q in zip(w[::4], y[H + at + d:H + at + d + N:4]))); say('compressed sound sits to the sample', best == 0, f'off by {best}')
main()
