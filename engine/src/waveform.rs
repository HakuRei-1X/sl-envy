//! Audio waveforms for the timeline: FFmpeg decodes to 16 kHz mono and the
//! peaks are reduced to at most ~20,000 levels per source.
use crate::media;
use std::{io::{Read,Seek,SeekFrom,Write,BufReader,BufWriter},path::Path,process::Stdio};

/// Peak levels (0–100) for one audio source, `pps` peaks per second.
#[derive(Clone, Debug, PartialEq)]
pub struct Wave { pub peaks: Vec<u8>, pub pps: f64, pub duration: f64 }

/// Spool one peak per 320 samples. Knowing the final count lets us group at
/// exactly the same boundaries as Python without keeping the PCM in memory.
fn reduce(pcm:impl Read)->std::io::Result<Wave>{
    let mut reader=BufReader::new(pcm);
    let mut file=tempfile::tempfile()?;
    let mut count=0usize;
    let mut block=[0u8;320*4];
    let mut bytes_read = 0;
    {
        let mut writer=BufWriter::new(&mut file);
        'audio: loop {
            let mut filled = 0;
            while filled < block.len() {
                match reader.read(&mut block[filled..]) {
                    Ok(0) => break 'audio,
                    Ok(read) => { filled += read; bytes_read += read; }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                }
            }
            let peak=block.chunks_exact(4).map(|b|f32::from_le_bytes(b.try_into().unwrap()).abs()).fold(0.0,f32::max);
            writer.write_all(&peak.to_le_bytes())?;
            count+=1;
        }
        writer.flush()?;
    }
    let grouping=count.div_ceil(20_000).max(1);
    file.seek(SeekFrom::Start(0))?;
    let mut reader=BufReader::new(file);
    let mut raw=Vec::with_capacity(count/grouping);
    for _ in 0..count/grouping {
        let mut peak=0.0_f32;
        for _ in 0..grouping {let mut bytes=[0;4];reader.read_exact(&mut bytes)?;peak=peak.max(f32::from_le_bytes(bytes));}
        raw.push(peak);
    }
    let mut sorted=raw.clone();
    sorted.sort_by(f32::total_cmp);
    let pos=sorted.len().saturating_sub(1) as f64*0.995;
    let reference=if sorted.is_empty(){1.0}else{
        let lower=sorted[pos.floor() as usize];
        let upper=sorted[pos.ceil() as usize];
        let value=lower+(upper-lower)*pos.fract() as f32;
        if value>0.0 {value} else {1.0}
    };
    let peaks=raw.into_iter().map(|x|((x/reference).clamp(0.0,1.0).powf(0.6)*100.0).round_ties_even() as u8).collect();
    Ok(Wave{peaks,pps:50.0/grouping as f64,duration:bytes_read as f64 / (16000.0 * 4.0)})
}

/// Decodes `path`'s first audio stream with FFmpeg into peaks.
pub fn decode(path:&Path)->Option<Wave>{
    let mut child=media::background_ffmpeg().args(["-nostdin","-v","error","-threads","1","-i"]).arg(path)
        .args(["-map","0:a:0","-vn","-ac","1","-ar","16000","-f","f32le","-"])
        .stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let result=reduce(child.stdout.take()?);
    if result.is_err(){let _=child.kill();}
    if child.wait().ok()?.success(){result.ok()}else{None}
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn waveform_matches_reference_percentile_and_drops_incomplete_block(){
        let pcm:Vec<_>=[0.0_f32,0.25,0.5,1.0].into_iter().flat_map(|v|std::iter::repeat_n(v,320)).chain([1.0;9]).flat_map(f32::to_le_bytes).collect();
        let wave=reduce(pcm.as_slice()).unwrap();
        assert_eq!(wave.pps,50.0);assert_eq!(wave.peaks,[0,44,66,100]);
    }
}
