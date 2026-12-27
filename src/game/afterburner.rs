//! What MSI Afterburner measures, while it runs. Windows gives a program
//! without administrator rights no processor temperature; Afterburner has a
//! driver for it and shares its numbers with everybody through a piece of
//! memory (documented in its SDK, `MAHMSharedMemory.h`). Only read here.

use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Memory::{FILE_MAP_READ, MEMORY_BASIC_INFORMATION, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, VirtualQuery};
use windows::core::w;

/// "MAHM"; something else while it starts or ends.
const SIGNATURE: u32 = 0x4D41_484D;
/// In an entry: its name (260 bytes), four more texts, then the value.
const NAME: usize = 260;
const VALUE: usize = 5 * NAME;
/// An entry of version 2 is longer; what we read is in the first one's part.
const ENTRY_LEAST: usize = VALUE + 4;
/// More than any PC has: a damaged header must not make us read on.
const ENTRIES_MOST: usize = 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Shared {
    pub cpu_temp: Option<f32>,
    pub gpu_temp: Option<f32>,
    /// In watts.
    pub cpu_power: Option<f32>,
    pub gpu_power: Option<f32>,
    /// Turns a minute of the card's first fan; 0 while it stands still.
    pub gpu_fan: Option<f32>,
    /// Only while RivaTuner Statistics Server runs beside it.
    pub fps: Option<f32>,
}

fn number(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// Reads the numbers out of a copy of the shared memory.
fn parse(bytes: &[u8]) -> Option<Shared> {
    if number(bytes, 0)? != SIGNATURE {
        return None;
    }
    let (head, count, size) = (number(bytes, 8)? as usize, number(bytes, 12)? as usize, number(bytes, 16)? as usize);
    if size < ENTRY_LEAST {
        return None;
    }
    let mut out = Shared::default();
    for i in 0..count.min(ENTRIES_MOST) {
        let Some(entry) = bytes.get(head + i * size..).filter(|e| e.len() >= ENTRY_LEAST) else { break };
        let name = entry[..NAME].split(|b| *b == 0).next().unwrap_or_default();
        // What it can't measure now is the largest float there is.
        let value = number(entry, VALUE).map(f32::from_bits).filter(|v| v.is_finite() && *v < 100_000.0);
        let slot = match name {
            b"CPU temperature" => &mut out.cpu_temp,
            // With two cards they are numbered; the first is the one that plays.
            b"GPU temperature" | b"GPU1 temperature" => &mut out.gpu_temp,
            b"CPU power" => &mut out.cpu_power,
            b"Power" | b"GPU1 power" => &mut out.gpu_power,
            b"Fan tachometer" | b"GPU1 fan tachometer" => &mut out.gpu_fan,
            b"Framerate" => &mut out.fps,
            _ => continue,
        };
        *slot = slot.or(value);
    }
    Some(out)
}

/// The numbers now; None while Afterburner doesn't run.
pub fn read() -> Option<Shared> {
    unsafe {
        let map = OpenFileMappingW(FILE_MAP_READ.0, false, w!("MAHMSharedMemory")).ok()?;
        let view = MapViewOfFile(map, FILE_MAP_READ, 0, 0, 0);
        let mut out = None;
        if !view.Value.is_null() {
            let mut region = MEMORY_BASIC_INFORMATION::default();
            if VirtualQuery(Some(view.Value), &mut region, size_of::<MEMORY_BASIC_INFORMATION>()) != 0 {
                // A copy: Afterburner writes into it while we read.
                let mut copy = vec![0u8; region.RegionSize];
                std::ptr::copy_nonoverlapping(view.Value as *const u8, copy.as_mut_ptr(), copy.len());
                out = parse(&copy);
            }
            let _ = UnmapViewOfFile(view);
        }
        let _ = CloseHandle(map);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory(entries: &[(&str, f32)]) -> Vec<u8> {
        const SIZE: usize = 1324;
        let mut b = Vec::new();
        for n in [SIGNATURE, 0x20000, 32, entries.len() as u32, SIZE as u32, 0, 0, 0] {
            b.extend(n.to_le_bytes());
        }
        for (name, v) in entries {
            let mut e = vec![0u8; SIZE];
            e[..name.len()].copy_from_slice(name.as_bytes());
            e[VALUE..VALUE + 4].copy_from_slice(&v.to_le_bytes());
            b.extend(e);
        }
        b
    }

    #[test]
    fn the_whole_processor_and_the_card_are_found_by_name() {
        let m = memory(&[("GPU temperature", 71.0), ("CPU1 temperature", 60.0), ("CPU temperature", 64.0), ("Framerate", 143.6), ("Power", 165.2), ("Power limit", 1.0), ("CPU power", 45.0), ("Fan tachometer", 1450.0), ("Fan tachometer 2", 1300.0)]);
        assert_eq!(parse(&m), Some(Shared { cpu_temp: Some(64.0), gpu_temp: Some(71.0), cpu_power: Some(45.0), gpu_power: Some(165.2), gpu_fan: Some(1450.0), fps: Some(143.6) }));
    }

    #[test]
    fn what_cannot_be_measured_is_left_out() {
        let m = memory(&[("Framerate", f32::MAX), ("CPU temperature", f32::NAN)]);
        assert_eq!(parse(&m), Some(Shared::default()));
    }

    #[test]
    fn damaged_or_unfinished_memory_gives_nothing_and_never_panics() {
        let m = memory(&[("CPU temperature", 50.0)]);
        assert_eq!(parse(&[]), None);
        assert_eq!(parse(&m[..20]), Some(Shared::default()), "cut off after the header");
        let mut closed = m.clone();
        closed[0] = 0;
        assert_eq!(parse(&closed), None);
        let mut many = m;
        many[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(parse(&many).unwrap().cpu_temp, Some(50.0));
    }

    /// cargo test live_afterburner -- --ignored --nocapture
    #[test]
    #[ignore = "reads this PC's sensors"]
    fn live_afterburner() {
        println!("{:?}", read());
    }
}
