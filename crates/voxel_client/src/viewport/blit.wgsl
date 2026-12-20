// The offscreen RGBA8 contains display-encoded RGB. On an sRGB attachment
// return linear light so the surface's fixed-function conversion runs once.
struct VsOut {
    @builtin(position) clip:vec4f,
    @location(0) uv:vec2f,
}
@group(0) @binding(1) var image:texture_2d<f32>;
@group(0) @binding(2) var linear_sampler:sampler;
@group(0) @binding(3) var plume:texture_2d<f32>;

@vertex
fn vertex(@builtin(vertex_index) id:u32)->VsOut {
    let uv=vec2f(f32((id<<1u)&2u),f32(id&2u));
    return VsOut(vec4f(uv*vec2f(2,-2)+vec2f(-1,1),0,1),uv);
}

fn resolve(uv:vec2f)->vec3f {
    let delta=1.0/vec2f(textureDimensions(image,0));
    let c=textureSampleLevel(image,linear_sampler,uv,0).rgb;
    // Mild edge smoothing for single-cell steps, preserving material details.
    let x=vec2f(delta.x,0.);
    let y=vec2f(0.,delta.y);
    let a=textureSampleLevel(image,linear_sampler,uv+x,0).rgb;
    let b=textureSampleLevel(image,linear_sampler,uv-x,0).rgb;
    let d=textureSampleLevel(image,linear_sampler,uv+y,0).rgb;
    let e=textureSampleLevel(image,linear_sampler,uv-y,0).rgb;
    let range=max(max(a,b),max(d,e))-min(min(a,b),min(d,e));
    let weight=smoothstep(0.12,0.40,dot(range,vec3f(0.21,0.72,0.07)));
    let base=mix(c,(a+b+d+e)*0.25,weight*0.34);
    if cam.jitter.z>0. {
        let scatter=textureSampleLevel(plume,linear_sampler,uv,0.);
        return base*(1.-scatter.a)+scatter.rgb;
    }
    return base;
}
@fragment
fn normal(in:VsOut)->@location(0) vec4f {
    return vec4f(resolve(in.uv),1.);
}
@fragment
fn srgb_surface(in:VsOut)->@location(0) vec4f {
    let c=resolve(in.uv);
    return vec4f(select(pow((c+0.055)/1.055,vec3f(2.4)),c/12.92,c<=vec3f(0.04045)),1.);
}
