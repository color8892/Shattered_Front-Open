//! Single-owner WinMM output. Three fixed blocks, no callback into Rust.
use super::{FRAMES, RATE};
use std::{
    ffi::c_void,
    mem::size_of,
    ptr, thread,
    time::{Duration, Instant},
};

type Handle = *mut c_void;
const STILL_PLAYING: u32 = 33;

#[repr(C, packed)]
struct Format {
    tag: u16,
    channels: u16,
    rate: u32,
    bytes_per_second: u32,
    alignment: u16,
    bits: u16,
    extra: u16,
}

#[repr(C)]
#[derive(Default)]
struct Header {
    data: *mut i16,
    length: u32,
    recorded: u32,
    user: usize,
    flags: u32,
    loops: u32,
    next: *mut Header,
    reserved: usize,
}
const SIZE: u32 = size_of::<Header>() as u32;

#[link(name = "winmm")]
unsafe extern "system" {
    fn waveOutOpen(
        out: *mut Handle,
        id: u32,
        format: *const Format,
        callback: usize,
        instance: usize,
        flags: u32,
    ) -> u32;
    fn waveOutPrepareHeader(device: Handle, h: *mut Header, n: u32) -> u32;
    fn waveOutWrite(device: Handle, h: *mut Header, n: u32) -> u32;
    fn waveOutUnprepareHeader(device: Handle, h: *mut Header, n: u32) -> u32;
    fn waveOutReset(device: Handle) -> u32;
    fn waveOutClose(device: Handle) -> u32;
}

struct Block {
    samples: [i16; FRAMES * 2],
    header: Header,
}

pub(super) fn stream(pump: &mut impl FnMut(&mut [i16]) -> bool) -> bool {
    let format = Format {
        tag: 1,
        channels: 2,
        rate: RATE as u32,
        bytes_per_second: RATE as u32 * 4,
        alignment: 4,
        bits: 16,
        extra: 0,
    };
    let mut device = ptr::null_mut();
    // SAFETY: WAVE_MAPPER, CALLBACK_NULL. WinMM copies this PCM description.
    if unsafe { waveOutOpen(&mut device, u32::MAX, &format, 0, 0, 0) } != 0 {
        return false;
    }
    // Owned allocations stay pinned until UnprepareHeader returns success. No
    // references into a block exist while the driver may still access it.
    let blocks: [*mut Block; 3] = std::array::from_fn(|_| {
        Box::into_raw(Box::new(Block {
            samples: [0; FRAMES * 2],
            header: Header::default(),
        }))
    });
    let mut prepared = [false; 3];
    // SAFETY: only this thread owns device and blocks. Prepare/write receive a
    // valid WAVEHDR and exact sample length. Never inspect asynchronous flags.
    unsafe {
        let clean = 'play: loop {
            for (i, block) in blocks.iter().copied().enumerate() {
                let hdr = &raw mut (*block).header;
                if prepared[i] {
                    let start = Instant::now();
                    loop {
                        match waveOutUnprepareHeader(device, hdr, SIZE) {
                            0 => break,
                            STILL_PLAYING if start.elapsed() < Duration::from_secs(1) => {
                                thread::sleep(Duration::from_millis(3))
                            }
                            _ => break 'play false,
                        }
                    }
                    prepared[i] = false;
                }
                if !pump(&mut (*block).samples) {
                    break 'play true;
                }
                *hdr = Header {
                    data: (*block).samples.as_mut_ptr(),
                    length: (FRAMES * 4) as u32,
                    ..Default::default()
                };
                if waveOutPrepareHeader(device, hdr, SIZE) != 0 {
                    break 'play false;
                }
                prepared[i] = true;
                if waveOutWrite(device, hdr, SIZE) != 0 {
                    break 'play false;
                }
            }
        };
        waveOutReset(device);
        for (i, block) in blocks.into_iter().enumerate() {
            // On device failure retain any buffers the driver still owns.
            if !prepared[i] || waveOutUnprepareHeader(device, &raw mut (*block).header, SIZE) == 0 {
                drop(Box::from_raw(block));
            }
        }
        waveOutClose(device);
        clean
    }
}

// WinMM's WAVEFORMATEX and WAVEHDR layouts on the supported Windows ABIs.
const _: () = assert!(size_of::<Format>() == 18);
const _: () = assert!(size_of::<Header>() == 16 + 4 * size_of::<usize>());
