// The transcoder's passes. Each works on ONE component of the picture (Y, Cb, Cr, or R, G, B, or alpha) as a float texture, so
// that a picture whose size and colour do not change comes out with the numbers it went in with.

// ---- the file's bytes -> a component: where its samples lie is told by FFmpeg's own description of the format
struct Unpack { width: u32, height: u32, pitch: u32, base: u32, step: u32, shift: u32, mask: u32, kind: u32, turns: u32, scale: f32, offset: f32, pad: u32 }
@group(0) @binding(0) var<uniform> un: Unpack;
@group(0) @binding(1) var<storage, read> raw: array<u32>;
@group(0) @binding(2) var un_out: texture_storage_2d<r32float, write>;
fn byte(at: u32) -> u32 { return (raw[at >> 2u] >> ((at & 3u) * 8u)) & 255u; }
@compute @workgroup_size(8, 8) fn unpack(@builtin(global_invocation_id) g: vec3<u32>) {
  let size = textureDimensions(un_out); if (g.x >= size.x || g.y >= size.y) { return; }
  var s = g.xy;   // quarter turns, clockwise
  if (un.turns == 1u) { s = vec2(g.y, un.height - 1u - g.x); } else if (un.turns == 2u) { s = vec2(un.width - 1u - g.x, un.height - 1u - g.y); } else if (un.turns == 3u) { s = vec2(un.width - 1u - g.y, g.x); }
  let at = un.base + s.y * un.pitch + s.x * un.step; var v: f32;
  if (un.kind == 0u) { v = f32(((byte(at)) >> un.shift) & un.mask); }
  else if (un.kind == 1u) { v = f32(((byte(at) | (byte(at + 1u) << 8u)) >> un.shift) & un.mask); }
  else if (un.kind == 2u) { v = unpack2x16float(byte(at) | (byte(at + 1u) << 8u)).x; }
  else { v = bitcast<f32>(byte(at) | (byte(at + 1u) << 8u) | (byte(at + 2u) << 16u) | (byte(at + 3u) << 24u)); }
  textureStore(un_out, vec2<i32>(g.xy), vec4((v - un.offset) * un.scale, 0.0, 0.0, 0.0));
}

// ---- one component to another grid, one axis at a time; first sample and weights for every column or row, made by the caller
struct Axis { taps: u32, count: u32, pad0: u32, pad1: u32 }
@group(0) @binding(0) var<uniform> ax: Axis;
@group(0) @binding(1) var<storage, read> starts: array<i32>;
@group(0) @binding(2) var<storage, read> weights: array<f32>;
@group(0) @binding(3) var ax_in: texture_2d<f32>;
@group(0) @binding(4) var ax_out: texture_storage_2d<r32float, write>;
@compute @workgroup_size(8, 8) fn across(@builtin(global_invocation_id) g: vec3<u32>) {
  let size = textureDimensions(ax_out); if (g.x >= size.x || g.y >= size.y) { return; } let last = i32(textureDimensions(ax_in).x) - 1; var v = 0.0;
  for (var i = 0u; i < ax.taps; i++) { v += weights[g.x * ax.taps + i] * textureLoad(ax_in, vec2(clamp(starts[g.x] + i32(i), 0, last), i32(g.y)), 0).x; }
  textureStore(ax_out, vec2<i32>(g.xy), vec4(v, 0.0, 0.0, 0.0));
}
@compute @workgroup_size(8, 8) fn down(@builtin(global_invocation_id) g: vec3<u32>) {
  let size = textureDimensions(ax_out); if (g.x >= size.x || g.y >= size.y) { return; } let last = i32(textureDimensions(ax_in).y) - 1; var v = 0.0;
  for (var i = 0u; i < ax.taps; i++) { v += weights[g.y * ax.taps + i] * textureLoad(ax_in, vec2(i32(g.x), clamp(starts[g.y] + i32(i), 0, last)), 0).x; }
  textureStore(ax_out, vec2<i32>(g.xy), vec4(v, 0.0, 0.0, 0.0));
}

// ---- three components -> three, by a matrix; over black by the alpha where the output has none
struct Mat { r0: vec4<f32>, r1: vec4<f32>, r2: vec4<f32>, flags: vec4<u32> }   // flags.x: times alpha; flags.y: linear light in, to BT.1886 codes first
@group(0) @binding(0) var<uniform> mt: Mat;
@group(0) @binding(1) var m0: texture_2d<f32>;
@group(0) @binding(2) var m1: texture_2d<f32>;
@group(0) @binding(3) var m2: texture_2d<f32>;
@group(0) @binding(4) var ma: texture_2d<f32>;
@group(0) @binding(5) var o0: texture_storage_2d<r32float, write>;
@group(0) @binding(6) var o1: texture_storage_2d<r32float, write>;
@group(0) @binding(7) var o2: texture_storage_2d<r32float, write>;
fn matrix(c: vec3<f32>) -> vec3<f32> { return vec3(dot(mt.r0.xyz, c), dot(mt.r1.xyz, c), dot(mt.r2.xyz, c)); }
@compute @workgroup_size(8, 8) fn mix3(@builtin(global_invocation_id) g: vec3<u32>) {
  let size = textureDimensions(o0); if (g.x >= size.x || g.y >= size.y) { return; } let p = vec2<i32>(g.xy);
  var c = matrix(vec3(textureLoad(m0, p, 0).x, textureLoad(m1, p, 0).x, textureLoad(m2, p, 0).x)); if (mt.flags.x != 0u) { c *= clamp(textureLoad(ma, p, 0).x, 0.0, 1.0); }
  textureStore(o0, p, vec4(c.x, 0.0, 0.0, 0.0)); textureStore(o1, p, vec4(c.y, 0.0, 0.0, 0.0)); textureStore(o2, p, vec4(c.z, 0.0, 0.0, 0.0));
}
// ---- to and from the one texture a colour chain works on
@group(0) @binding(8) var joined: texture_storage_2d<rgba16float, write>;
@compute @workgroup_size(8, 8) fn join(@builtin(global_invocation_id) g: vec3<u32>) {
  let size = textureDimensions(joined); if (g.x >= size.x || g.y >= size.y) { return; } let p = vec2<i32>(g.xy);
  textureStore(joined, p, vec4(matrix(vec3(textureLoad(m0, p, 0).x, textureLoad(m1, p, 0).x, textureLoad(m2, p, 0).x)), 1.0));
}
@compute @workgroup_size(8, 8) fn split(@builtin(global_invocation_id) g: vec3<u32>) {
  let size = textureDimensions(o0); if (g.x >= size.x || g.y >= size.y) { return; } let p = vec2<i32>(g.xy);
  var rgb = pow(max(textureLoad(m0, p, 0).rgb, vec3(0.0)), vec3(1.0 / 2.4)); if (mt.flags.x != 0u) { rgb *= clamp(textureLoad(ma, p, 0).x, 0.0, 1.0); }
  let c = matrix(rgb); textureStore(o0, p, vec4(c.x, 0.0, 0.0, 0.0)); textureStore(o1, p, vec4(c.y, 0.0, 0.0, 0.0)); textureStore(o2, p, vec4(c.z, 0.0, 0.0, 0.0));
}

// ---- a component -> the output's bytes: whole numbers, and black outside the picture's place
struct Pack { width: u32, height: u32, x0: u32, y0: u32, w: u32, h: u32, stride: u32, base: u32, bytes: u32, black: u32, low: f32, high: f32, scale: f32, offset: f32, dither: f32, salt: f32 }
@group(0) @binding(0) var<uniform> pk: Pack;
@group(0) @binding(1) var pk_in: texture_2d<f32>;
@group(0) @binding(2) var<storage, read_write> bytes_out: array<u32>;
fn code(x: u32, y: u32) -> u32 {
  if (x < pk.x0 || y < pk.y0 || x >= pk.x0 + pk.w || y >= pk.y0 + pk.h) { return pk.black; }
  // a fixed pattern of half a step either way: it breaks up bands, stands still, and leaves whole numbers whole
  let n = (fract(52.9829189 * fract(0.06711056 * (f32(x) + pk.salt) + 0.00583715 * (f32(y) + pk.salt))) - 0.5) * 0.996;   // a hair less than half, for what the sums before it round
  let v = textureLoad(pk_in, vec2<i32>(i32(x - pk.x0), i32(y - pk.y0)), 0).x * pk.scale + pk.offset;
  return u32(clamp(floor(v + 0.5 + n * pk.dither), pk.low, pk.high));
}
@compute @workgroup_size(8, 8) fn pack(@builtin(global_invocation_id) g: vec3<u32>) {
  let per = 4u / pk.bytes; if (g.x >= pk.stride || g.y >= pk.height) { return; } var word = 0u;
  for (var i = 0u; i < per; i++) { let x = g.x * per + i; if (x < pk.width) { word |= code(x, g.y) << (i * 8u * pk.bytes); } }
  bytes_out[pk.base + g.y * pk.stride + g.x] = word;
}
