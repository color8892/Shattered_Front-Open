// The packed stream has single weapons (0), or ten consecutive joints (1..10).
@group(0) @binding(1) var surface:texture_2d<u32>;
@group(0) @binding(2) var<uniform> sight:array<vec4u,3907>;
@group(0) @binding(3) var<storage,read> retained:array<vec4f>;
struct Segment { a:vec4f, b:vec4f }
@group(0) @binding(4) var<storage,read_write> segments:array<Segment>;
struct Draw { vertices:u32, count:atomic<u32>, first:u32, base:u32 }
@group(0) @binding(5) var<storage,read_write> args:Draw;

fn observed(p:vec3f)->bool {
    if any(p.xz<vec2f(0.)) || any(p.xz>=vec2f(8000.)){return false;}
    let cell=vec2u(p.xz/32.);
    let k=cell.x+250u*cell.y;
    let flag=sight[k/16u][(k/4u)%4u]>>((k%4u)*8u);
    return (flag&7u)==2u;
}
// Center-relative pixels and the same ray distance as the voxel pass.
fn project(p:vec3f,scale:f32)->vec3f {
    let a=cam.angles;
    let delta=p.xz-cam.focus_width_top.xy;
    let px=vec2f(dot(delta,vec2f(a.y,-a.x)),dot(delta,a.xy)*a.z-(p.y-cam.world.y)*a.w);
    return vec3f(px*scale-cam.jitter.xy,(cam.focus_width_top.w-p.y)/a.z);
}

@compute @workgroup_size(64)
fn cull(@builtin(global_invocation_id) id:vec3u) {
    let i=id.x;
    if i>=arrayLength(&retained){return;}
    let item=retained[i];
    let kind=u32(item.w);
    let dims=vec2f(textureDimensions(surface,0));
    let scale=dims.x/cam.focus_width_top.z;
    let coarse=scale<2.;
    if (coarse && kind!=1u) || !observed(item.xyz){return;}
    var a=item.xyz;
    var b=a;
    var radius=1.55;
    if kind==0u {
        a+=vec3f(-3.6,.36,-1.);
        b+=vec3f(3.6,.36,1.);
        radius=.36;
        if !observed(a) || !observed(b){return;}
    } else if coarse {
        radius=2.4;
    } else if kind>1u {
        let parent=array<u32,10>(0,0,0,2,0,4,0,6,0,8);
        let p=retained[i+1u-kind+parent[kind-1u]].xyz;
        // Never join a detached limb across a gap or into unobserved terrain.
        if distance(a,p)<5. && observed(p) {b=p;}
        radius=select(.78,1.2,kind==2u);
    }
    let x=project(a,scale);
    let y=project(b,scale);
    let r=max(.7,radius*scale);
    let edge=dims*.5+vec2f(r);
    if any(min(x.xy,y.xy)>edge) || any(max(x.xy,y.xy)< -edge) || max(x.z,y.z)<0.{return;}
    let slot=atomicAdd(&args.count,1u);
    segments[slot]=Segment(vec4f(x,r),vec4f(y,item.w));
}

struct Out {
    @builtin(position) pos:vec4f,
    @location(0) local:vec2f,
    @location(1) depth:f32,
    @location(2) @interpolate(flat) params:vec3f,
}

@vertex fn vertex(@builtin(vertex_index) id:u32,@location(0) a:vec4f,@location(1) b:vec4f)->Out {
    let uv=array<vec2f,6>(vec2f(-1,-1),vec2f(1,-1),vec2f(-1,1),
                           vec2f(-1,1),vec2f(1,-1),vec2f(1,1))[id];
    let v=b.xy-a.xy;
    let len=length(v);
    let axis=select(vec2f(1.,0.),v/max(.0001,len),len>.0001);
    let half_len=len*.5;
    let local=uv*vec2f(half_len+a.w,a.w);
    let p=(a.xy+b.xy)*.5+axis*local.x+vec2f(-axis.y,axis.x)*local.y;
    let ndc=p*vec2f(2.,-2.)/vec2f(textureDimensions(surface,0));
    let depth=select(a.z,b.z,uv.x>0.);
    return Out(vec4f(ndc,depth*cam.angles.z/1024.,1.),local,depth,vec3f(half_len,a.w,b.w));
}

@fragment fn fragment(in:Out)->@location(0) vec4f {
    let face=textureLoad(surface,vec2i(in.pos.xy),0).xy;
    if face.y!=0u && bitcast<f32>(face.x)<in.depth {discard;}
    let r=length(vec2f(max(0.,abs(in.local.x)-in.params.x),in.local.y))/in.params.y;
    if r>1. {discard;}
    var tint=select(vec3f(.34,.36,.25),vec3f(.25,.27,.20),in.params.z>6.);
    if in.params.z==0. {tint=select(vec3f(.21,.22,.23),vec3f(.42,.30,.18),in.local.x<0.);}
    return vec4f(tint*(1.14-.52*r*r),1.);
}
