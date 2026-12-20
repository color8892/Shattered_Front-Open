//! 單張驗證用讀回。只有指定擷取的幀才配置緩衝並等待 GPU。
use std::{
    fs::File,
    io::{BufWriter, Write},
    path::Path,
    sync::mpsc,
    time::Duration,
};
use wgpu::{BufferUsages as Usage, Device, Texture, TextureFormat};

/// One outstanding PNG. The viewport joins it before the next capture or exit.
pub(super) type PngJob = std::thread::JoinHandle<Result<(), String>>;

pub(super) struct Readback {
    buffer: wgpu::Buffer,
    width: u32,
    height: u32,
    stride: u32,
    bgra: bool,
}

impl Readback {
    pub fn encode(device: &Device, encoder: &mut wgpu::CommandEncoder, source: &Texture) -> Self {
        let width = source.width();
        let height = source.height();
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let stride = (width * 4).div_ceil(align) * align;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("preview readback"),
            size: u64::from(height) * u64::from(stride),
            usage: Usage::COPY_DST | Usage::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            source.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: Some(height),
                },
            },
            source.size(),
        );
        Self {
            buffer,
            width,
            height,
            stride,
            bgra: source.format().remove_srgb_suffix() == TextureFormat::Bgra8Unorm,
        }
    }

    /// Finish GPU readback here and return the PNG file result through the join handle.
    pub fn save(self, device: &Device, path: &Path) -> Result<PngJob, Box<dyn std::error::Error>> {
        let (tx, rx) = mpsc::channel();
        self.buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |r| {
                let _ = tx.send(r);
            });
        let timeout = Duration::from_secs(10);
        device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(timeout),
        })?;
        rx.recv_timeout(timeout)??;
        let mapped = self.buffer.slice(..).get_mapped_range()?;
        let mut data = Vec::with_capacity((self.width * self.height * 4) as usize);
        for row in mapped.chunks_exact(self.stride as usize) {
            data.extend_from_slice(&row[..self.width as usize * 4]);
        }
        drop(mapped);
        self.buffer.unmap();
        let width = self.width;
        let height = self.height;
        let bgra = self.bgra;
        let path = path.to_owned();
        // The worker owns only copied CPU bytes, never the mapped GPU buffer.
        let handle = std::thread::Builder::new()
            .name("png-capture".into())
            .spawn(move || {
                if bgra {
                    for pixel in data.as_chunks_mut::<4>().0 {
                        pixel.swap(0, 2);
                    }
                }
                let encode = || -> Result<(), Box<dyn std::error::Error>> {
                    let mut output = BufWriter::new(File::create_new(&path)?);
                    let mut png = png::Encoder::new(&mut output, width, height);
                    png.set_color(png::ColorType::Rgba);
                    png.set_depth(png::BitDepth::Eight);
                    png.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
                    let mut writer = png.write_header()?;
                    writer.write_image_data(&data)?;
                    writer.finish()?;
                    output.flush()?;
                    Ok(())
                };
                encode().map_err(|e| format!("{}: {e}", path.display()))
            })?;
        Ok(handle)
    }
}
