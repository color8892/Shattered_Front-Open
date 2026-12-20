// Shared by the renderer and the GPU readback check. X varies first, then Z, then Y.
@group(1) @binding(0) var<storage,read> grid:array<u32>;
@group(1) @binding(1) var<storage,read> pool0:array<u32>;
@group(1) @binding(2) var<storage,read> pool1:array<u32>;
@group(1) @binding(3) var<storage,read> pool2:array<u32>;
@group(1) @binding(4) var<storage,read> pool3:array<u32>;
@group(1) @binding(5) var<storage,read> pool4:array<u32>;
@group(1) @binding(6) var<storage,read> pool5:array<u32>;

fn pool_word(page:u32, i:u32)->u32 {
    switch page {
        case 0u: { return pool0[i]; }
        case 1u: { return pool1[i]; }
        case 2u: { return pool2[i]; }
        case 3u: { return pool3[i]; }
        case 4u: { return pool4[i]; }
        case 5u: { return pool5[i]; }
        default: { return 0u; }
    }
}

// The original grid is unchanged. Optional columns use absolute word offsets.
// The final 32x32 GPU-only table marks allocated 256x256 regions conservatively.
fn has_towers()->bool {
    return arrayLength(&grid)>8000000u;
}

fn upper_region(v:vec3i)->bool {
    let region=vec2u(v.xz)>>vec2u(8u);
    return grid[arrayLength(&grid)-1024u+region.x+32u*region.y]!=0u;
}

fn entry_at(v:vec3i)->u32 {
    let c=vec3u(v)>>vec3u(4u);
    let tile=c.x+500u*c.z;
    if c.y<32u {return grid[tile+250000u*c.y];}
    if !has_towers() || c.y>=288u {return 0u;}
    let start=grid[8000000u+tile];
    if start==0u {return 0u;}
    return grid[start+c.y-32u];
}

fn lookup(entry:u32, v:vec3i, slots:u32)->u32 {
    if (entry&0x80000000u)==0u { return entry&255u; }
    let id=entry&0x3fffffffu;
    let p=vec3u(v)&vec3u(15u);
    let offset=p.x+16u*(p.z+16u*p.y);
    let packed=pool_word(id/slots,(id%slots)*1024u+(offset>>2u));
    return (packed>>((offset&3u)*8u))&255u;
}

fn map_voxel(v:vec3i,slots:u32)->u32 {
    if any(v<vec3i(0)) || any(v>=vec3i(8000,4608,8000)) { return 0u; }
    if v.y>=512 && (!has_towers() || !upper_region(v)) {return 0u;}
    return lookup(entry_at(v),v,slots);
}
