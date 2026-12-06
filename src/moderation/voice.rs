//! 語音驗證 (09-28 電話確認, 整合計畫步驟 8): digits read aloud in one voice
//! message. There is no Opus encoder here, so the clips of 0–9 (Mandarin and
//! English, espeak-ng; see assets/licenses/voice.md) are recorded once as
//! Ogg/Opus, and their packets are laid end to end, with silence between,
//! into one new Ogg stream: pages, lacing, granule positions and the Ogg CRC
//! written here.
use anyhow::{Context, Result, anyhow, bail, ensure};
use rand::{Rng, RngCore, SeedableRng};
use std::sync::OnceLock;

/// Opus always decodes at 48 kHz.
const SAMPLE_RATE: u32 = 48_000;
/// Audio packets on one page at most (a second of 20 ms packets).
const PAGE_PACKETS: usize = 50;
/// Silence before the first digit, between two digits and after the last,
/// in 20 ms packets: 0.2–0.6 s, 0.3–0.8 s and 0.2 s.
const LEAD: (usize, usize) = (10, 30);
const GAP: (usize, usize) = (15, 40);
const TAIL: usize = 10;
const VENDOR: &str = "gouer";

/// The clips of 0..9 per voice: 普通話 (cmn), English (en).
const ZH: [&[u8]; 10] = [
    include_bytes!("../../assets/voice/zh/0.opus"),
    include_bytes!("../../assets/voice/zh/1.opus"),
    include_bytes!("../../assets/voice/zh/2.opus"),
    include_bytes!("../../assets/voice/zh/3.opus"),
    include_bytes!("../../assets/voice/zh/4.opus"),
    include_bytes!("../../assets/voice/zh/5.opus"),
    include_bytes!("../../assets/voice/zh/6.opus"),
    include_bytes!("../../assets/voice/zh/7.opus"),
    include_bytes!("../../assets/voice/zh/8.opus"),
    include_bytes!("../../assets/voice/zh/9.opus"),
];
const EN: [&[u8]; 10] = [
    include_bytes!("../../assets/voice/en/0.opus"),
    include_bytes!("../../assets/voice/en/1.opus"),
    include_bytes!("../../assets/voice/en/2.opus"),
    include_bytes!("../../assets/voice/en/3.opus"),
    include_bytes!("../../assets/voice/en/4.opus"),
    include_bytes!("../../assets/voice/en/5.opus"),
    include_bytes!("../../assets/voice/en/6.opus"),
    include_bytes!("../../assets/voice/en/7.opus"),
    include_bytes!("../../assets/voice/en/8.opus"),
    include_bytes!("../../assets/voice/en/9.opus"),
];
const SILENCE: &[u8] = include_bytes!("../../assets/voice/silence.opus");

/// A recording's audio packets and the samples its decoder skips first.
struct Clip {
    pre_skip: u16,
    packets: Vec<Vec<u8>>,
}
struct Library {
    zh: Vec<Clip>,
    en: Vec<Clip>,
    /// One 20 ms packet of silence, repeated for every pause.
    silence: Vec<u8>,
    pre_skip: u16,
}
fn library() -> Result<&'static Library> {
    static LIBRARY: OnceLock<std::result::Result<Library, String>> = OnceLock::new();
    LIBRARY
        .get_or_init(|| load().map_err(|e| format!("{e:#}")))
        .as_ref()
        .map_err(|e| anyhow!("voice clips: {e}"))
}
/// Read the embedded clips once: every page checked, every clip mono.
fn load() -> Result<Library> {
    let silence = clip(SILENCE).context("silence")?;
    let packet = silence
        .packets
        .get(silence.packets.len() / 2)
        .context("an empty silence clip")?
        .clone();
    ensure!(samples(&packet)? == 960, "the silence packet is not 20 ms");
    let voice = |clips: &[&[u8]; 10]| -> Result<Vec<Clip>> {
        let mut read = vec![];
        for (digit, bytes) in clips.iter().enumerate() {
            read.push(clip(bytes).with_context(|| format!("digit {digit}"))?);
        }
        Ok(read)
    };
    Ok(Library {
        zh: voice(&ZH)?,
        en: voice(&EN)?,
        silence: packet,
        pre_skip: silence.pre_skip,
    })
}

/// The Ogg CRC-32: polynomial 0x04C11DB7, most significant bit first, no
/// initial or final inversion (over a page whose CRC field is zero).
pub fn ogg_crc(data: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0u32; 256];
        let mut i = 0;
        while i < 256 {
            let mut crc = (i as u32) << 24;
            let mut bit = 0;
            while bit < 8 {
                crc = if crc & 0x8000_0000 != 0 {
                    (crc << 1) ^ 0x04C1_1DB7
                } else {
                    crc << 1
                };
                bit += 1;
            }
            table[i] = crc;
            i += 1;
        }
        table
    };
    data.iter().fold(0, |crc, byte| {
        (crc << 8) ^ TABLE[((crc >> 24) as u8 ^ byte) as usize]
    })
}

/// The 48 kHz samples one Opus packet decodes to, from its TOC byte (RFC 6716
/// 3.1): SILK 10/20/40/60 ms, Hybrid 10/20 ms, CELT 2.5/5/10/20 ms, times the
/// frames it holds (code 0: one, 1 and 2: two, 3: counted in the next byte).
pub fn samples(packet: &[u8]) -> Result<u32> {
    let toc = *packet.first().context("an empty Opus packet")?;
    let config = toc >> 3;
    let frame = match config {
        0..=11 => [480, 960, 1920, 2880][usize::from(config % 4)],
        12..=15 => [480, 960][usize::from(config % 2)],
        _ => [120, 240, 480, 960][usize::from(config % 4)],
    };
    let frames = match toc & 3 {
        0 => 1,
        1 | 2 => 2,
        _ => u32::from(
            packet
                .get(1)
                .context("an Opus packet without its frame count")?
                & 0x3F,
        ),
    };
    Ok(frame * frames)
}

/// The packets of an Ogg stream (one logical stream, checked page by page).
fn packets(bytes: &[u8]) -> Result<Vec<Vec<u8>>> {
    let (mut packets, mut partial, mut at) = (vec![], Vec::new(), 0);
    while at < bytes.len() {
        let header = bytes.get(at..at + 27).context("a cut Ogg page")?;
        ensure!(&header[..4] == b"OggS" && header[4] == 0, "not an Ogg page");
        let count = usize::from(header[26]);
        let lacing = bytes
            .get(at + 27..at + 27 + count)
            .context("a cut Ogg page")?;
        let size = 27 + count + lacing.iter().map(|l| usize::from(*l)).sum::<usize>();
        let mut page = bytes.get(at..at + size).context("a cut Ogg page")?.to_vec();
        let stored = u32::from_le_bytes([page[22], page[23], page[24], page[25]]);
        page[22..26].fill(0);
        ensure!(ogg_crc(&page) == stored, "an Ogg page fails its CRC");
        let mut body = 27 + count;
        for &length in lacing {
            partial.extend_from_slice(&page[body..body + usize::from(length)]);
            body += usize::from(length);
            if length < 255 {
                packets.push(std::mem::take(&mut partial));
            }
        }
        at += size;
    }
    ensure!(partial.is_empty(), "an Ogg stream ends inside a packet");
    Ok(packets)
}

/// A mono Ogg/Opus recording: its header's pre-skip and its audio packets.
fn clip(bytes: &[u8]) -> Result<Clip> {
    let mut packets = packets(bytes)?.into_iter();
    let head = packets.next().context("no OpusHead")?;
    ensure!(
        head.len() >= 19 && head.starts_with(b"OpusHead"),
        "no OpusHead"
    );
    if head[9] != 1 || head[18] != 0 {
        bail!("a voice clip must be mono");
    }
    let tags = packets.next().context("no OpusTags")?;
    ensure!(tags.starts_with(b"OpusTags"), "no OpusTags");
    let packets: Vec<Vec<u8>> = packets.collect();
    for packet in &packets {
        samples(packet)?;
    }
    Ok(Clip {
        pre_skip: u16::from_le_bytes([head[10], head[11]]),
        packets,
    })
}

/// One Ogg page holding whole `packets`.
fn page(out: &mut Vec<u8>, serial: u32, sequence: u32, granule: u64, flags: u8, packets: &[&[u8]]) {
    let mut lacing = vec![];
    for packet in packets {
        lacing.extend(std::iter::repeat_n(255u8, packet.len() / 255));
        lacing.push((packet.len() % 255) as u8);
    }
    let start = out.len();
    out.extend_from_slice(b"OggS");
    out.push(0);
    out.push(flags);
    out.extend_from_slice(&granule.to_le_bytes());
    out.extend_from_slice(&serial.to_le_bytes());
    out.extend_from_slice(&sequence.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.push(lacing.len() as u8);
    out.extend_from_slice(&lacing);
    for packet in packets {
        out.extend_from_slice(packet);
    }
    let crc = ogg_crc(&out[start..]);
    out[start + 22..start + 26].copy_from_slice(&crc.to_le_bytes());
}

/// `code`'s digits read out in `language` (English for "en", else 普通話)
/// as one Ogg/Opus voice message, with its length in whole seconds (rounded
/// up). The pauses and the stream's serial come from `seed`: the same seed
/// gives the same bytes, so showing a challenge again adds no fresh variant.
pub fn digits(code: &str, language: &str, seed: u64) -> Result<(Vec<u8>, u32)> {
    let library = library()?;
    let voice = if language == "en" {
        &library.en
    } else {
        &library.zh
    };
    let mut rng = rand::rngs::StdRng::seed_from_u64(seed);
    let silence = library.silence.as_slice();
    let mut audio: Vec<&[u8]> = vec![silence; rng.gen_range(LEAD.0..=LEAD.1)];
    for (i, c) in code.chars().enumerate() {
        let digit = c.to_digit(10).context("a spoken code takes digits only")?;
        if i > 0 {
            audio.extend(std::iter::repeat_n(silence, rng.gen_range(GAP.0..=GAP.1)));
        }
        audio.extend(voice[digit as usize].packets.iter().map(Vec::as_slice));
    }
    audio.extend(std::iter::repeat_n(silence, TAIL));
    let serial = rng.next_u32();
    let mut out = Vec::with_capacity(audio.iter().map(|p| p.len() + 1).sum::<usize>() + 4096);
    let mut head = b"OpusHead".to_vec();
    head.push(1);
    head.push(1);
    head.extend_from_slice(&library.pre_skip.to_le_bytes());
    head.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    head.extend_from_slice(&0i16.to_le_bytes());
    head.push(0);
    page(&mut out, serial, 0, 0, 0x02, &[&head]);
    let mut tags = b"OpusTags".to_vec();
    tags.extend_from_slice(&(VENDOR.len() as u32).to_le_bytes());
    tags.extend_from_slice(VENDOR.as_bytes());
    tags.extend_from_slice(&0u32.to_le_bytes());
    page(&mut out, serial, 1, 0, 0, &[&tags]);
    let (mut granule, mut sequence, mut start) = (0u64, 2u32, 0);
    while start < audio.len() {
        let (mut end, mut segments) = (start, 0);
        while end < audio.len() && end - start < PAGE_PACKETS {
            let needed = audio[end].len() / 255 + 1;
            if segments + needed > 255 {
                break;
            }
            segments += needed;
            granule += u64::from(samples(audio[end])?);
            end += 1;
        }
        ensure!(end > start, "an Opus packet too long for one page");
        let last = end == audio.len();
        page(
            &mut out,
            serial,
            sequence,
            granule,
            if last { 0x04 } else { 0 },
            &audio[start..end],
        );
        sequence += 1;
        start = end;
    }
    let played = granule.saturating_sub(u64::from(library.pre_skip));
    let seconds = played.div_ceil(u64::from(SAMPLE_RATE));
    Ok((out, u32::try_from(seconds)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ogg_crc_and_opus_durations() -> Result<()> {
        // The CRC-32/POSIX register without its final inversion.
        assert_eq!(ogg_crc(b"123456789"), 0x89A1_897F);
        assert_eq!(ogg_crc(b""), 0);
        // Pages written by libogg (opusenc) check out, header and audio.
        for bytes in ZH.iter().chain(&EN).chain([&SILENCE]) {
            let (mut at, mut pages) = (0, 0);
            while at < bytes.len() {
                let count = usize::from(bytes[at + 26]);
                let size = 27
                    + count
                    + bytes[at + 27..at + 27 + count]
                        .iter()
                        .map(|l| usize::from(*l))
                        .sum::<usize>();
                let mut page = bytes[at..at + size].to_vec();
                let stored = u32::from_le_bytes(page[22..26].try_into()?);
                page[22..26].fill(0);
                assert_eq!(ogg_crc(&page), stored);
                at += size;
                pages += 1;
            }
            assert!(pages >= 3, "OpusHead, OpusTags and audio");
        }
        // A changed byte no longer checks out.
        let mut broken = SILENCE.to_vec();
        let last = broken.len() - 1;
        broken[last] ^= 1;
        assert!(packets(&broken).is_err());
        // 48 kHz samples per packet, from the TOC byte.
        for (packet, expected) in [
            (&[0xF8][..], 960),        // CELT fullband 20 ms, one frame
            (&[0x08][..], 960),        // SILK narrowband 20 ms
            (&[0x00][..], 480),        // SILK 10 ms
            (&[0x18][..], 2880),       // SILK 60 ms
            (&[0x10][..], 1920),       // SILK 40 ms
            (&[0x60][..], 480),        // Hybrid 10 ms
            (&[0x78][..], 960),        // Hybrid fullband 20 ms
            (&[0x80][..], 120),        // CELT 2.5 ms
            (&[0x88][..], 240),        // CELT 5 ms
            (&[0x79][..], 1920),       // code 1: two equal frames
            (&[0xFA, 0x10][..], 1920), // code 2: two frames
            (&[0x0B, 0x03][..], 2880), // code 3: three SILK 20 ms frames
            (&[0xFB, 0x85][..], 4800), // code 3, VBR and padding flags: five
        ] {
            assert_eq!(samples(packet)?, expected, "{packet:02X?}");
        }
        assert!(samples(&[]).is_err());
        assert!(samples(&[0x0B]).is_err(), "code 3 without its count");
        // Every clip is mono, 20 ms packets, as generated.
        let library = library()?;
        assert_eq!(library.pre_skip, 312);
        assert_eq!(samples(&library.silence)?, 960);
        for clip in library.zh.iter().chain(&library.en) {
            assert_eq!(clip.pre_skip, library.pre_skip);
            assert!((10..=60).contains(&clip.packets.len()));
        }
        // A code with anything but digits cannot be spoken.
        assert!(digits("12a4", "zh-CN", 1).is_err());
        let (first, _) = digits("0918", "zh-CN", 7)?;
        assert_eq!(
            digits("0918", "zh-CN", 7)?.0,
            first,
            "same seed, same bytes"
        );
        assert_ne!(digits("0918", "zh-CN", 8)?.0, first);
        assert_ne!(digits("0918", "en", 7)?.0, first);
        Ok(())
    }
}
