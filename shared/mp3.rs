//! The picker and the server agree on ID3 boundaries and complete Layer III
//! frames. Decoding the samples is a separate, server-only admission check.

const MPEG1: [usize; 15] = [
    0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
];
const MPEG2: [usize; 15] = [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];
pub const MAX_DURATION_SECONDS: usize = 20 * 60;

/// Duration of an admissible upload, including the twenty-minute limit.
pub fn duration(bytes: &[u8]) -> Option<f64> {
    for_each_frame(bytes, |_, _| Some(()))
}

/// Visit each complete Layer III frame with its sample count per channel.
pub fn for_each_frame(
    bytes: &[u8],
    mut visit: impl FnMut(&[u8], usize) -> Option<()>,
) -> Option<f64> {
    let mut frames = bytes;
    if bytes.starts_with(b"ID3") {
        let tag = bytes.get(..10)?;
        if !matches!(tag[3], 3 | 4) || tag[4] == 255 {
            return None;
        }
        let mut size = 0;
        for &byte in &tag[6..10] {
            if byte >= 128 {
                return None;
            }
            size = size * 128 + usize::from(byte);
        }
        let footer = tag[3] == 4 && tag[5] & 0x10 != 0;
        frames = bytes.get(size + if footer { 20 } else { 10 }..)?;
    }

    let (mut sample_rate, mut samples) = (0, 0);
    while !frames.is_empty() {
        if frames.len() == 128 && frames.starts_with(b"TAG") {
            break;
        }
        let [0xff, version, flags, _] = *frames.get(..4)? else {
            return None;
        };
        let (bitrates, divisor) = match version & 0xfe {
            0xfa => (MPEG1, 1),
            0xf2 => (MPEG2, 2),
            _ => return None,
        };
        let bitrate = *bitrates.get(usize::from(flags >> 4))?;
        let rate = [44100, 48000, 32000].get(usize::from((flags >> 2) & 3))? / divisor;
        if bitrate == 0 || (sample_rate != 0 && sample_rate != rate) {
            return None;
        }
        sample_rate = rate;
        let padding = usize::from((flags >> 1) & 1);
        let (frame, rest) =
            frames.split_at_checked(144_000 / divisor * bitrate / rate + padding)?;
        let count = 1152 / divisor;
        samples += count;
        if samples > rate * MAX_DURATION_SECONDS {
            return None;
        }
        visit(frame, count)?;
        frames = rest;
    }
    (sample_rate > 0 && samples >= sample_rate / 20).then(|| samples as f64 / sample_rate as f64)
}
