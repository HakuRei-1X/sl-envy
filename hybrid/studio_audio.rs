//! Version 1 of the PCM interface used by the Python editor's ctypes bridge.
use std::slice;

#[no_mangle]
pub extern "C" fn ls_audio_abi() -> u32 { 1 }

// The caller owns two aligned, non-overlapping float buffers for this call.
unsafe fn reduce(input: *const f32, len: usize, block: usize, output: *mut f32,
                 capacity: usize, metric: fn(&[f32]) -> f32) -> usize {
    if input.is_null() || output.is_null() || block == 0 ||
       len > isize::MAX as usize / size_of::<f32>() { return 0; }
    let count = len / block;
    if capacity < count { return 0; }
    let samples = slice::from_raw_parts(input, len);
    let result = slice::from_raw_parts_mut(output, count);
    for (dst, chunk) in result.iter_mut().zip(samples.chunks_exact(block)) {
        *dst = metric(chunk);
    }
    count
}

#[no_mangle]
pub unsafe extern "C" fn ls_peak_blocks(input: *const f32, len: usize, block: usize,
                                        output: *mut f32, capacity: usize) -> usize {
    reduce(input, len, block, output, capacity, |samples|
        samples.iter().fold(0f32, |peak, &v| peak.max(v.abs())))
}

#[no_mangle]
pub unsafe extern "C" fn ls_power_blocks(input: *const f32, len: usize, block: usize,
                                         output: *mut f32, capacity: usize) -> usize {
    reduce(input, len, block, output, capacity, |samples|
        (samples.iter().map(|&v| (v as f64).powi(2)).sum::<f64>() / samples.len() as f64) as f32)
}
