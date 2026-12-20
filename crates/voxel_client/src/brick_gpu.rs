//! M1-08 靜態地圖 GPU 駐留。只在載入地圖時建置，逐幀沿用綁定。
use std::time::Duration;
use voxel_sim::map::bricks::{DENSE, MAX_DENSE, UNIFORM};
use wgpu::{Buffer, BufferUsages, Device, ErrorFilter, Limits, Queue};

/// 16³ × 1 Byte，每頁以完整槽位切分。最後一頁不配置多餘槽位。
pub const CAPACITY: u32 = MAX_DENSE as u32;
const BRICK_BYTES: u64 = 4096;
const GRID_LEN: usize = 500 * 500 * 32;
const UPPER_START: usize = GRID_LEN + 250_000;
const REGION_WORDS: usize = 32 * 32;
const GRID_BYTES: u64 = (GRID_LEN * size_of::<u32>()) as u64;
const MAX_PAGES: u32 = 6;
const UPLOAD_BYTES: usize = 16 << 20;

// wgpu 30 的 Vulkan 與 DX12 後端也限制單一 storage binding 的 signed byte offset。
fn page_limit(l: &Limits) -> Result<u32, String> {
    let bytes = l
        .max_buffer_size
        .min(l.max_storage_buffer_binding_size)
        .min(i32::MAX as u64);
    if bytes < GRID_BYTES {
        return Err(format!(
            "brick grid needs {GRID_BYTES} bytes, binding permits {bytes}"
        ));
    }
    // 第 0 組色盤 + 第 1 組索引和六個靜態頁。第 0 組還有其他非 storage 資源。
    if l.max_storage_buffers_per_shader_stage < MAX_PAGES + 2
        || l.max_bind_groups < 2
        || l.max_bindings_per_bind_group < 12
        || l.max_storage_textures_per_shader_stage < 2
    {
        return Err(
            "brick renderer requires 8 storage buffers per stage and two bind groups".into(),
        );
    }
    Ok((bytes / BRICK_BYTES) as u32)
}

/// 用顯示卡上限選擇需請求的單頁大小。其餘沿用檢視場的 WebGPU 基線。
pub fn limits(adapter: &Limits) -> Result<Limits, String> {
    let max = page_limit(adapter)?;
    let needed = CAPACITY.div_ceil(max);
    let slots = if needed <= MAX_PAGES {
        CAPACITY.div_ceil(needed)
    } else {
        max
    };
    let bytes = u64::from(slots) * BRICK_BYTES;
    let base = Limits::default();
    let want = Limits {
        max_buffer_size: base.max_buffer_size.max(bytes),
        max_storage_buffer_binding_size: base.max_storage_buffer_binding_size.max(bytes),
        ..base
    };
    let mut failure = None;
    want.check_limits_with_fail_fn(adapter, true, |key, desired, available| {
        failure = Some(format!(
            "device {key} requires {desired}, adapter reports {available}"
        ));
    });
    if let Some(err) = failure {
        return Err(err);
    }
    Ok(want)
}

#[derive(Debug)]
struct Plan {
    allocated: u32,
    page_slots: u32,
}

impl Plan {
    fn new(l: &Limits, used: u32, reserve: bool) -> Result<Self, String> {
        let max = page_limit(l)?;
        let available = (max * MAX_PAGES).min(CAPACITY);
        if used > available {
            return Err(format!(
                "map needs {used} unique dense slots, device supports {available}"
            ));
        }
        let allocated = if reserve && available == CAPACITY {
            CAPACITY
        } else if reserve && used > 0 && available - used >= crate::demolition::SPARE as u32 {
            used + crate::demolition::SPARE as u32
        } else {
            used
        };
        // 所有頁使用相同的定址步幅，只縮短尾頁；零頁也維持合法的著色器除數。
        let page_slots = allocated.div_ceil(allocated.div_ceil(max).max(1)).max(1);
        Ok(Self {
            allocated,
            page_slots,
        })
    }

    fn sizes(&self) -> impl Iterator<Item = u64> {
        (0..self.allocated)
            .step_by(self.page_slots as usize)
            .map(|base| u64::from((self.allocated - base).min(self.page_slots)) * BRICK_BYTES)
    }
}

/// Trap recoverable GPU allocation errors during initial map staging.
pub(crate) fn checked<T>(device: &Device, create: impl FnOnce() -> T) -> Result<T, wgpu::Error> {
    let oom = device.push_error_scope(ErrorFilter::OutOfMemory);
    let internal = device.push_error_scope(ErrorFilter::Internal);
    let validation = device.push_error_scope(ErrorFilter::Validation);
    let resource = create();
    // 每個 scope 都必須依相反順序 pop，不能以短路運算跳過其中一個。
    let validation = pollster::block_on(validation.pop());
    let internal = pollster::block_on(internal.pop());
    let oom = pollster::block_on(oom.pop());
    match validation.or(internal).or(oom) {
        Some(err) => Err(err),
        None => Ok(resource),
    }
}

fn buffer(device: &Device, label: &str, bytes: u64) -> Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: bytes,
        usage: BufferUsages::STORAGE | BufferUsages::COPY_DST | BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    })
}

fn allocate(device: &Device, plan: &Plan) -> Result<Vec<Buffer>, wgpu::Error> {
    plan.sizes()
        .map(|bytes| checked(device, || buffer(device, "dense brick page", bytes)))
        .collect()
}

// 同一時間只提交一段暫存資料。這是切入地圖的載入步驟，不能放進每幀繪圖。
fn transfer(device: &Device, queue: &Queue, target: &Buffer, data: &[u8]) -> Result<(), String> {
    for (i, bytes) in data.chunks(UPLOAD_BYTES).enumerate() {
        let idx = checked(device, || {
            queue.write_buffer(target, (i * UPLOAD_BYTES) as u64, bytes);
            queue.submit([])
        })
        .map_err(|e| format!("brick upload: {e}"))?;
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(idx),
                timeout: Some(Duration::from_secs(5)),
            })
            .map_err(|e| format!("brick upload completion: {e}"))?;
    }
    Ok(())
}

fn valid_entry(entry: u32, used: u32) -> bool {
    entry == 0
        || (1..=255).contains(&entry.wrapping_sub(UNIFORM))
        || entry.wrapping_sub(DENSE) < used
}

// Build a conservative skip table only for maps using upper columns.
// Allocated columns stay marked even after damage changes their contents.
fn upper_regions(entries: &[u32]) -> Result<[u32; REGION_WORDS], String> {
    let mut regions = [0; REGION_WORDS];
    let directory = entries
        .get(GRID_LEN..UPPER_START)
        .ok_or("missing tower directory")?;
    for (tile, &start) in directory.iter().enumerate() {
        if start == 0 {
            continue;
        }
        let start = start as usize;
        if start < UPPER_START
            || !(start - UPPER_START).is_multiple_of(256)
            || start + 256 > entries.len()
        {
            return Err(format!("invalid tower offset at {tile}"));
        }
        regions[(tile % 500) / 16 + 32 * ((tile / 500) / 16)] = 1;
    }
    Ok(regions)
}

/// 第 1 組只讀 storage。網格和頁面保留 COPY_SRC，供整合時抽樣讀回。
pub struct BrickGpu {
    /// x + 500 * (z + 500 * y)，每格一個 u32。
    pub grid: Buffer,
    /// 真正配置的頁，依槽位遞增，未用頁不會被著色器讀取。
    pub pages: Vec<Buffer>,
    /// 一般頁的槽位數；WGSL 以除法和餘數定址。
    pub page_slots: u32,
    /// 實際配置的槽位數，包括已配置的空閒槽位。
    pub allocated: u32,
    /// 已上傳的相異密集分塊數。
    pub used: u32,
    dummy: Buffer,
}

impl BrickGpu {
    /// 模型檢視場的佔位資源。此時著色器應停用地圖取樣。
    pub fn empty(device: &Device) -> Self {
        let dummy = buffer(device, "no active map", 4);
        Self {
            grid: dummy.clone(),
            pages: Vec::new(),
            page_slots: 1,
            allocated: 0,
            used: 0,
            dummy,
        }
    }

    pub(crate) fn has_towers(&self) -> bool {
        self.grid.size() > GRID_BYTES
    }

    /// 檢查定址後一次上傳。裝置無法保留完整容量時，至少須能容納整張圖。
    pub fn upload(
        device: &Device,
        queue: &Queue,
        entries: &[u32],
        dense: &[[u8; 4096]],
    ) -> Result<Self, String> {
        if entries.len() < GRID_LEN || dense.len() > CAPACITY as usize {
            return Err(format!(
                "invalid brick map: {} cells and {} slots",
                entries.len(),
                dense.len()
            ));
        }
        let plan = Plan::new(&device.limits(), dense.len() as u32, true)?;
        Self::upload_pages(device, queue, entries, dense, plan)
    }

    /// 僅供短測。用獨立的 11 個相鄰 X 軸格址跨越六頁，末頁只有一槽。
    pub(crate) fn audit_pages(
        device: &Device,
        queue: &Queue,
        dense: &[[u8; 4096]; 11],
    ) -> Result<Self, String> {
        let entries: [u32; 11] = std::array::from_fn(|i| DENSE | i as u32);
        let plan = Plan {
            allocated: 11,
            page_slots: 2,
        };
        Self::upload_pages(device, queue, &entries, dense, plan)
    }

    fn upload_pages(
        device: &Device,
        queue: &Queue,
        entries: &[u32],
        dense: &[[u8; 4096]],
        mut plan: Plan,
    ) -> Result<Self, String> {
        let used = dense.len() as u32;
        let upper = entries.len() > GRID_LEN;
        let regions = upper.then(|| upper_regions(entries)).transpose()?;
        let grid_bytes = std::mem::size_of_val(entries) as u64
            + if upper { (REGION_WORDS * 4) as u64 } else { 0 };
        let limits = device.limits();
        if grid_bytes
            > limits
                .max_buffer_size
                .min(limits.max_storage_buffer_binding_size)
        {
            return Err(format!(
                "brick grid exceeds device binding: {grid_bytes} bytes"
            ));
        }
        let invalid = entries[..entries.len().min(GRID_LEN)]
            .iter()
            .position(|&v| !valid_entry(v, used))
            .or_else(|| {
                entries
                    .get(UPPER_START..)?
                    .iter()
                    .position(|&v| !valid_entry(v, used))
                    .map(|i| i + UPPER_START)
            });
        if let Some(i) = invalid {
            return Err(format!(
                "invalid brick address 0x{:08x} at index {i}",
                entries[i]
            ));
        }

        let (grid, dummy) = checked(device, || {
            (
                buffer(device, "brick grid", grid_bytes),
                buffer(device, "unused page", 4),
            )
        })
        .map_err(|e| format!("brick grid allocation: {e}"))?;
        let pages = match allocate(device, &plan) {
            Err(wgpu::Error::OutOfMemory { .. }) if plan.allocated > used => {
                // 放棄尚未上傳的預留頁，讓驅動釋放後再縮到實際需求。
                device
                    .poll(wgpu::PollType::Poll)
                    .map_err(|e| format!("brick page release: {e}"))?;
                let compact = used + crate::demolition::SPARE as u32;
                if compact < plan.allocated {
                    plan = Plan::new(&device.limits(), compact, false)?;
                    match allocate(device, &plan) {
                        Err(wgpu::Error::OutOfMemory { .. }) => {
                            plan = Plan::new(&device.limits(), used, false)?;
                            allocate(device, &plan)
                        }
                        result => result,
                    }
                } else {
                    plan = Plan::new(&device.limits(), used, false)?;
                    allocate(device, &plan)
                }
            }
            other => other,
        }
        .map_err(|e| format!("brick pool ({} slots): {e}", plan.allocated))?;

        if let Some(regions) = regions {
            queue.write_buffer(
                &grid,
                std::mem::size_of_val(entries) as u64,
                bytemuck::cast_slice(&regions),
            );
        }
        transfer(device, queue, &grid, bytemuck::cast_slice(entries))?;
        for (page, data) in pages.iter().zip(dense.chunks(plan.page_slots as usize)) {
            transfer(device, queue, page, data.as_flattened())?;
        }
        Ok(Self {
            grid,
            pages,
            page_slots: plan.page_slots,
            allocated: plan.allocated,
            used,
            dummy,
        })
    }

    /// WGSL group 1 的 binding 0 是索引，1–6 為頁。只綁已寫區間及破壞預留槽，避免首次讀取時清零整個池。
    pub fn bind_group(
        &self,
        device: &Device,
        layout: &wgpu::BindGroupLayout,
    ) -> Result<wgpu::BindGroup, String> {
        let mut entries = Vec::with_capacity((MAX_PAGES + 1) as usize);
        entries.push(wgpu::BindGroupEntry {
            binding: 0,
            resource: self.grid.as_entire_binding(),
        });
        for i in 0..MAX_PAGES {
            let slots = self
                .used
                .saturating_add(crate::demolition::SPARE as u32)
                .min(self.allocated)
                .saturating_sub(i * self.page_slots)
                .min(self.page_slots);
            let resource = if slots == 0 {
                self.dummy.as_entire_binding()
            } else {
                wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &self.pages[i as usize],
                    offset: 0,
                    size: wgpu::BufferSize::new(u64::from(slots) * BRICK_BYTES),
                })
            };
            entries.push(wgpu::BindGroupEntry {
                binding: i + 1,
                resource,
            });
        }
        checked(device, || {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("map index and brick pages"),
                layout,
                entries: &entries,
            })
        })
        .map_err(|e| format!("brick bindings: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn adapter(bytes: u64) -> Limits {
        Limits {
            max_buffer_size: bytes.max(256 << 20),
            max_storage_buffer_binding_size: bytes,
            ..Limits::default()
        }
    }

    #[test]
    fn full_pool_respects_binding_limits_and_exact_capacity() {
        for (bytes, pages) in [
            (4_u64 << 30, 2),
            (1_500 << 20, 3),
            (1_024 << 20, 4),
            (700 << 20, 5),
            (530 << 20, 6),
        ] {
            let l = adapter(bytes);
            let requested = limits(&l).unwrap();
            assert!(requested.check_limits(&l));
            let p = Plan::new(&requested, CAPACITY, true).unwrap();
            assert_eq!(p.sizes().count(), pages);
            assert_eq!(p.sizes().sum::<u64>(), 3_276_800_000);
            assert!(
                p.sizes()
                    .all(|n| n.is_multiple_of(BRICK_BYTES) && n <= (i32::MAX as u64) && n <= bytes)
            );
        }
    }

    #[test]
    fn reduced_device_supports_only_complete_maps() {
        let l = limits(&adapter(128 << 20)).unwrap();
        let p = Plan::new(&l, 6 * 32_768, true).unwrap();
        assert_eq!(p.sizes().count(), 6);
        assert_eq!(p.allocated, 6 * 32_768);
        assert!(Plan::new(&l, 6 * 32_768 + 1, true).is_err());
        let small = Plan::new(&l, 60000, true).unwrap();
        assert_eq!(small.allocated, 60000 + crate::demolition::SPARE as u32);
        let empty = Plan::new(&l, 0, true).unwrap();
        assert_eq!(empty.sizes().count(), 0);
        assert_ne!(empty.page_slots, 0);
        let mut insufficient = l;
        insufficient.max_storage_buffers_per_shader_stage = 7;
        assert!(limits(&insufficient).is_err());
    }

    #[test]
    fn buffer_limit_can_be_lower_than_storage_limit() {
        let mut l = adapter(2 << 30);
        l.max_buffer_size = 900 << 20;
        let p = Plan::new(&limits(&l).unwrap(), 13, true).unwrap();
        assert_eq!(p.sizes().count(), 4);
        assert_eq!(
            Plan::new(&l, 13, false).unwrap().sizes().sum::<u64>(),
            13 * BRICK_BYTES
        );
        assert!(Plan::new(&l, CAPACITY + 1, true).is_err());
        l.max_buffer_size = GRID_BYTES - 1;
        assert!(limits(&l).is_err());
    }

    #[test]
    fn sparse_column_regions_validate_absolute_offsets() {
        let mut grid = vec![0; UPPER_START + 256];
        grid[UPPER_START - 1] = UPPER_START as u32;
        let regions = upper_regions(&grid).unwrap();
        assert_eq!(regions[REGION_WORDS - 1], 1);
        assert_eq!(regions.iter().sum::<u32>(), 1);
        grid[UPPER_START - 1] += 1;
        assert!(upper_regions(&grid).is_err());
    }

    #[test]
    fn grid_addresses_must_reference_live_slots() {
        for entry in [0, 0x4000_0001, 0x4000_00ff, 0x8000_0000, 0x8000_0001] {
            assert!(valid_entry(entry, 2));
        }
        for entry in [1, 0x4000_0000, 0x4000_0100, 0x8000_0002, 0xc000_0001] {
            assert!(!valid_entry(entry, 2));
        }
        assert!(!valid_entry(0x8000_0000, 0));
    }
}
