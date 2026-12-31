use std::ffi::c_void;
use std::ptr::null_mut;

/// Finds a function of Opus, or null.
pub fn symbol(_: *mut c_void, name: &str) -> *mut c_void {
    use opusic_sys::*;
    match name {
        "opus_encoder_create" => opus_encoder_create as *mut c_void,
        "opus_encoder_ctl" => opus_encoder_ctl as *mut c_void,
        "opus_encode_float" => opus_encode_float as *mut c_void,
        "opus_encoder_destroy" => opus_encoder_destroy as *mut c_void,
        "opus_decoder_create" => opus_decoder_create as *mut c_void,
        "opus_decode_float" => opus_decode_float as *mut c_void,
        "opus_decoder_destroy" => opus_decoder_destroy as *mut c_void,
        "opus_packet_get_nb_samples" => opus_packet_get_nb_samples as *mut c_void,
        _ => null_mut(),
    }
}
