// Coordinates in 12.5 cm cells. Empty bricks skip to the next 2 m boundary.
@group(0) @binding(0) var<storage,read> grid:array<u32>;
@group(0) @binding(1) var<storage,read> bricks:array<u32>;
@group(0) @binding(2) var<storage,read_write> pixels:array<u32>;
@group(0) @binding(3) var<uniform> camera:vec4f;

override raster_width:u32=1920u;
override raster_height:u32=1080u;

fn sample_cell(p:vec3u)->u32{
    let b=p/16u;
    let key=grid[b.x+500u*(b.z+500u*b.y)];
    if(key==0u){return 0u;}
    let i=p.x%16u+16u*(p.z%16u+16u*(p.y%16u));
    let word=bricks[(key-1u)*1024u+i/4u];
    return 1u+((word>>(8u*(i%4u)))&255u);
}

fn trace(origin:vec3f,dir:vec3f,ceiling:f32)->vec4f{
    // Keep integer cell coordinates. A tiny world-space nudge can round
    // straight back to the same plane on a nearly axis-aligned ray.
    let stride=select(vec3f(-1),vec3f(1),dir>=vec3f(0));
    let upper=max(stride,vec3f(0));
    let inv=stride/max(abs(dir),vec3f(1e-20));
    let lower=min(stride,vec3f(0));
    var cell=floor(origin*stride)*stride+lower;
    var normal=vec3f(0,1,0);
    // At most 128 vertical and ceil(128*sqrt(2)/0.93)+2 horizontal crossings.
    for(var i=0;i<328;i++){
        if(any(cell<vec3f(0))||any(cell>=vec3f(8000,ceiling,8000))){break;}
        let v=sample_cell(vec3u(cell));
        if(v>1u){return vec4f(normal,f32(v-1u));}
        let size=select(1.0,16.0,v==0u);
        let base=floor(cell/size)*size;
        let plane=base+upper*size;
        let times=select((plane-origin)*inv,vec3f(1e30),dir==vec3f(0));
        let d=min(times.x,min(times.y,times.z));
        let crossed=times<=vec3f(d);
        normal=select(vec3f(0),-stride,crossed);
        // Non-crossing axes stay inside this brick, even on a rounded tie.
        // Directional floor also advances a descending axis exactly on
        // a voxel plane inside the next brick.
        let inside=clamp(floor((origin+dir*d)*stride)*stride+lower,base,base+size-1.0);
        cell=select(inside,plane+lower,crossed);
    }
    return vec4f(0);
}
@compute @workgroup_size(8,8)
fn main(@builtin(global_invocation_id) id:vec3u){
    if(id.x>=raster_width || id.y>=raster_height){return;}
    let uv=(vec2f(id.xy)+0.5-0.5*vec2f(f32(raster_width),f32(raster_height)))/f32(raster_width);
    let view=normalize(vec3f(cos(camera.z),-0.93,sin(camera.z)));
    let right=normalize(cross(view,vec3f(0,1,0)));
    let far=normalize(vec3f(view.x,0,view.z));
    let ground=vec3f(camera.x,0,camera.y)+abs(camera.w)*(uv.x*right-uv.y*far/abs(view.y));
    // A contains only 10-cell walls. Start just above the top plane.
    let start=ground+view*(select(10.25,127.98,camera.w>0.0)/view.y);
    // Only subtractive edits are allowed. Reject rays whose entire segment
    // misses the fixture bounds, before fetching any sparse page entries.
    let lo=min(start.xz,ground.xz);
    let hi=max(start.xz,ground.xz);
    let city=all(hi>=vec2f(3399,3407))&&all(lo<=vec2f(4601,4593));
    let wall=hi.y>=3699.0&&lo.y<=4301.0&&
        ((hi.x>=2319.0&&lo.x<=2322.0)||(hi.x>=5679.0&&lo.x<=5682.0));
    var hit=vec4f(0);
    if(select(wall,city,camera.w>0.0)){
        hit=trace(start,view,128.0);
    }
    let block=abs(fract((ground.xz-4000.0)/320.0+0.5)-0.5)*320.0;
    let edge=min(block.x,block.y);
    let inside=camera.w>0.0&&all(abs(ground.xz-4000.0)<vec2f(648));
    let cell=floor(ground.xz*0.25);
    let noise=fract(sin(dot(cell,vec2f(65.3,17.1)))*1732.1);
    var col=vec3f(0.42,0.50,0.32)+0.045*noise;
    if(inside){
        if(edge<29.0){col=vec3f(0.27,0.29,0.30)+0.025*noise;}
        if(edge<1.0&&fract((ground.x+ground.z)/24.0)<0.5){col=vec3f(0.75,0.72,0.58);}
        if(edge>=29.0&&edge<40.0){col=vec3f(0.63,0.61,0.55);}
    }
    if(any(ground.xz<vec2f(0))||any(ground.xz>=vec2f(8000))){col=vec3f(0.10,0.13,0.15);}
    if(hit.w>0.0){
        let palette=array<vec3f,7>(vec3f(0),vec3f(0.82,0.74,0.60),vec3f(0.23,0.34,0.38),vec3f(0.68,0.33,0.22),vec3f(0.47,0.52,0.52),vec3f(0.93,0.86,0.71),vec3f(0.51,0.42,0.32));
        col=palette[u32(hit.w)]*(0.55+0.5*max(0.0,dot(hit.xyz,normalize(vec3f(-0.65,1.0,-0.35)))));
    }
    pixels[id.x+raster_width*id.y]=pack4x8unorm(vec4f(col,select(0.0,1.0,hit.w>0.0)));
}
@group(0) @binding(4) var canvas:texture_storage_2d<rgba8unorm,write>;
@compute @workgroup_size(8,8)
fn light(@builtin(global_invocation_id) id:vec3u){
    if(id.x>=raster_width || id.y>=raster_height){return;}
    let raw=unpack4x8unorm(pixels[id.x+raster_width*id.y]);
    var col=raw.rgb;
    if(raw.a<0.5){
    let uv=(vec2f(id.xy)+0.5-0.5*vec2f(f32(raster_width),f32(raster_height)))/f32(raster_width);
    let view=normalize(vec3f(cos(camera.z),-0.93,sin(camera.z)));
    let right=normalize(cross(view,vec3f(0,1,0)));
    let far=normalize(vec3f(view.x,0,view.z));
    let ground=vec3f(camera.x,0,camera.y)+abs(camera.w)*(uv.x*right-uv.y*far/abs(view.y));
    let city=all(abs(ground.xz-4000.0)<vec2f(700,650));
    let wall=abs(abs(ground.x-4000.0)-1680.0)<16.0&&abs(ground.z-4000.0)<310.0;
    if(select(wall,city,camera.w>0.0)&&trace(ground+vec3f(0,0.1,0),normalize(vec3f(-0.65,1,-0.35)),select(10.0,102.0,camera.w>0.0)).w>0.0){
        col*=vec3f(0.64,0.69,0.76);
    }
    }
    textureStore(canvas,vec2i(id.xy),vec4f(col,1));
}
