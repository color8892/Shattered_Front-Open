@group(0) @binding(1) var<uniform> field:array<vec4f,2>;
@group(0) @binding(2) var medium:texture_3d<f32>;
@group(0) @binding(3) var linear_filter:sampler;
@group(0) @binding(4) var depth:texture_2d<u32>;
@group(0) @binding(5) var plume:texture_storage_2d<rgba8unorm,write>;

@compute @workgroup_size(8,8)
fn integrate(@builtin(global_invocation_id) gid:vec3u) {
    let dims=textureDimensions(plume);
    if any(gid.xy>=dims){return;}
    let id=vec2i(gid.xy);
    let size=textureDimensions(depth,0);
    let px=min(size-1u,gid.xy*2u+1u);
    let uv=(vec2f(px)+.5+cam.jitter.xy-vec2f(size)*.5)*cam.focus_width_top.z/f32(size.x);
    let yaw=cam.angles.xy;
    let floor_xz=cam.focus_width_top.xy+vec2f(yaw.y,-yaw.x)*uv.x+yaw*(uv.y/cam.angles.z);
    let ray=vec3f(-yaw.x*cam.angles.w,-cam.angles.z,-yaw.y*cam.angles.w);
    let o=vec3f(floor_xz.x,cam.world.y,floor_xz.y)-ray*((cam.focus_width_top.w-cam.world.y)/cam.angles.z);
    let stop=bitcast<f32>(textureLoad(depth,vec2i(px),0).x);
    let extent=4.*vec3f(textureDimensions(medium,0));
    let d=select(ray,vec3f(.000001),abs(ray)<vec3f(.000001));
    let t0=(field[0].xyz-o)/d;
    let t1=t0+extent/d;
    let lo=min(t0,t1);
    let hi=max(t0,t1);
    let near_t=max(0.,max(lo.x,max(lo.y,lo.z)));
    let far_t=min(stop,min(hi.x,min(hi.y,hi.z)));
    var rgb=vec3f(0.);
    var trans=1.;
    if near_t<far_t {
        let ds=max(3.,(far_t-near_t)/28.);
        var t=near_t+ds*.5;
        for(var i=0;i<28;i++){
            if t>=far_t || trans<.035 {break;}
            let st=(o+ray*t-field[0].xyz)/extent;
            let rho=textureSampleLevel(medium,linear_filter,st,0.).w;
            if rho>.005 {
                let shadow=textureSampleLevel(medium,linear_filter,st+vec3f(-.02,.043,.02),0.).w;
                let scatter=mix(vec3f(.78,.79,.77),vec3f(.29,.30,.32),min(1.,shadow*.93));
                let alpha=1.-exp(-rho*ds*.115);
                rgb+=trans*alpha*scatter;
                trans*=1.-alpha;
            }
            t+=ds;
        }
    }
    textureStore(plume,id,vec4f(rgb,1.-trans));
}
