//! A remote sequence's facts for the project and the Inspector (canon row 624). FFmpeg reads such a file's container
//! and its sound, and finds a picture it has no decoder for; what the picture is - its size, rate, length, timecode,
//! and the linear light it arrives as - is stated by the clip's provider.
use qcv_meta::VideoMetadata;

/// What the extraction found, with the provider's facts laid over it. Unchanged where no provider reads the path or
/// answers for it.
pub fn with_facts(path: &str, mut m: VideoMetadata) -> VideoMetadata {
    let Some((provider, c)) = qcv_player::remote_decoder::facts(path) else { return m };
    let fps = c.rate.0.max(1) as f64 / c.rate.1.max(1) as f64;
    m.loaded = true; m.unsupported_codec = false;
    (m.width, m.height, m.frame_rate, m.total_frames, m.duration) = (c.width as i32, c.height as i32, fps, c.frames.min(i32::MAX as u64) as i32, c.frames as f64 / fps);
    if m.video_codec.is_empty() { m.video_codec = provider; }
    // the picture as it arrives: half-float RGB, linear light, the primaries the open asked for, full range
    (m.pixel_format, m.bit_depth, m.has_alpha, m.is_rgb) = ("rgbaf16le".into(), 16, false, true);
    (m.sar_num, m.sar_den, m.is_anamorphic, m.rotation_deg) = (1, 1, false, 0);
    (m.colorspace, m.color_primaries, m.color_transfer, m.color_range) = ("rgb".into(), "bt2020".into(), "linear".into(), "full".into());
    (m.nclc_tag, m.container_range_tag, m.is_hdr_content) = (String::new(), String::new(), false);
    if !c.timecode.is_empty() { m.has_embedded_timecode = true; m.embedded_timecode = c.timecode.clone(); }
    if m.camera_model.is_empty() { m.camera_model = c.camera.clone(); }
    m
}
/// The video extraction for a path: a remote sequence's with its provider's facts.
pub fn request(meta: &qcv_meta::MetadataService, id: &str, path: &str) {
    if qcv_player::remote_decoder::reads(path) { meta.request_video_extraction_with(id, path, with_facts) } else { meta.request_video_extraction(id, path) }
}
