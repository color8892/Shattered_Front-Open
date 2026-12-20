// Deferred projection onto only the nearest solid from the original ray.
// The face and normal stay in the owning grid's frame. A rotating turret
// needs a new camera transform, never a per-frame rewrite of every mark.
@group(0) @binding(1) var surface:texture_2d<u32>;

struct Varying {
    @builtin(position) pos: vec4f,
    @location(0) uv: vec2f,
    @location(1) depth: f32,
    @location(2) @interpolate(flat) normal: vec3f,
    @location(3) @interpolate(flat) owner: u32,
    @location(4) @interpolate(flat) kind: u32,
    @location(5) @interpolate(flat) seed: f32,
}

fn yaw(v:vec3f,sc:vec2f)->vec3f {
    return vec3f(sc.y*v.x+sc.x*v.z,v.y,sc.y*v.z-sc.x*v.x);
}

@vertex fn vertex(@builtin(vertex_index) id:u32,
    @location(0) anchor:vec4f, @location(1) normal_kind:vec4f,
    @location(2) tangent_seed:vec4f, @location(3) radii:vec2f) -> Varying {
    let corners=array<vec2f,6>(vec2f(-1,-1),vec2f(1,-1),vec2f(-1,1),
                               vec2f(-1,1),vec2f(1,-1),vec2f(1,1));
    let uv=corners[id];
    let owner=u32(anchor.w);
    let n=normal_kind.xyz;
    let t=tangent_seed.xyz;
    var p=anchor.xyz+t*uv.x*radii.x+cross(n,t)*uv.y*radii.y;
    if normal_kind.w==254. {
        let theta=tangent_seed.x*2.39996;
        let age=tangent_seed.w/30.;
        let radius=radii.x*(.37+age*.42)*(.85+.15*sin(theta*3.));
        let right=vec3f(cam.angles.y,0.,-cam.angles.x);
        let up=vec3f(-cam.angles.x*cam.angles.z,cam.angles.w,-cam.angles.y*cam.angles.z);
        p=anchor.xyz+vec3f(cos(theta)*radius,7.+age*(13.+6.*sin(theta)),sin(theta)*radius)
             +(right*uv.x+up*uv.y*.76)*(10.+age*23.);
    }
    if normal_kind.w==255. {
        // A world-space launch in cells, projected as a tumbling faceted chip.
        // Position is computed from the fixed step age, independent of frame rate.
        let cell=vec3u(anchor.xyz);
        let h=(cell.x*73856093u)^(cell.y*19349663u)^(cell.z*83492791u);
        let angle=f32(h & 1023u)*0.006135923;
        let seconds=tangent_seed.w/30.;
        let speed=5.+f32((h>>10u)&15u);
        let lift=9.+f32((h>>14u)&15u);
        let turn=angle+seconds*(6.+f32((h>>18u)&7u));
        let local=vec2f(uv.x*0.35,uv.y*0.25);
        let offset=vec2f(local.x*cos(turn)-local.y*sin(turn),local.x*sin(turn)+local.y*cos(turn));
        let right=vec3f(cam.angles.y,0.,-cam.angles.x);
        let up=vec3f(-cam.angles.x*cam.angles.z,cam.angles.w,-cam.angles.y*cam.angles.z);
        p=anchor.xyz+vec3f(cos(angle)*speed,lift-39.24*seconds,sin(angle)*speed)*seconds
           +right*offset.x+up*offset.y;
    }
    if cam.world.w>0. && owner!=0u {
        let u=cam.bodies[select(SIDE_SLOTS-1u,2u*SIDE_SLOTS-1u,owner>2u)];
        if owner==2u || owner==4u {
            let ring=vec3f(cam.turret.z,0,cam.turret.w);
            p=yaw(p-ring,u.sc.zw)+ring;
        }
        p=yaw(p-cam.pivot.xyz,u.sc.xy)+u.pos.xyz;
    }else if owner==2u {
        let ring=vec3f(cam.turret.z,0.,cam.turret.w);
        p=yaw(p-ring,cam.turret.xy)+ring;
    }
    if cam.world.w==0. && owner!=0u {
        p=yaw(p-cam.pivot.xyz,cam.pose.zw)+vec3f(cam.pose.x,cam.pivot.w,cam.pose.y);
    }
    let dims=vec2f(textureDimensions(surface));
    let delta=p.xz-cam.focus_width_top.xy;
    let a=cam.angles;
    let px=vec2f(dot(delta,vec2f(a.y,-a.x)), dot(delta,a.xy)*a.z-(p.y-cam.world.y)*a.w)
        *dims.x/cam.focus_width_top.z-cam.jitter.xy;
    let ndc=px*vec2f(2.,-2.)/dims;
    return Varying(vec4f(ndc,0.,1.),uv,(cam.focus_width_top.w-p.y)/a.z,
                   n,owner,u32(normal_kind.w),tangent_seed.w);
}

// Seeded chipped edges, radial cracks and anisotropic streaks. Coverage
// falls off over a screen pixel even when a hit is much smaller than a voxel.
@fragment fn fragment(in:Varying) -> @location(0) vec4f {
    let uv=in.uv;
    let r=length(uv);
    let aa=clamp(fwidth(r)*0.6,0.012,0.32);
    let face=textureLoad(surface,vec2i(in.pos.xy),0).xy;
    if in.kind==254u {
        if face.y!=0u && bitcast<f32>(face.x)<in.depth {discard;}
        let grain=sin(uv.x*9.+1.1)*sin(uv.y*8.-.5);
        let fade=1.-smoothstep(.12,.98,r+grain*.085);
        return vec4f(vec3f(.52,.46,.39)+grain*.034,.48*fade*(1.-in.seed/30.));
    }
    if in.kind==255u {
        if face.y!=0u && bitcast<f32>(face.x)<in.depth {discard;}
        let d=max(abs(uv.x)*0.86+abs(uv.y)*0.48,abs(uv.y));
        if d>1. {discard;}
        let shade=select(select(0.54,0.76,uv.x>0.),1.,uv.y>abs(uv.x)*0.46-0.12);
        return vec4f(vec3f(0.69,0.56,0.43)*shade,1.-smoothstep(14.,21.,in.seed));
    }
    if face.y==0u || face.y / 8u != in.owner || abs(bitcast<f32>(face.x)-in.depth)>0.04 {discard;}
    let faces=array<vec3f,7>(vec3f(0),vec3f(1,0,0),vec3f(-1,0,0),vec3f(0,1,0),
                       vec3f(0,-1,0),vec3f(0,0,1),vec3f(0,0,-1));
    if dot(in.normal,faces[face.y%8u]) < 0.25881904 {discard;}
    let a=atan2(uv.y,uv.x+0.00001)+in.seed;
    let grit=sin(a*7.0)*0.07+cos(a*13.+r*5.)*0.06+sin(a*27.)*0.035;
    let radius=r+grit*r;
    let lip=0.5+dot(uv,vec2f(0.36,-0.41));
    let pit=vec3f(0.056,0.042,0.033);
    var edge=vec3f(0.34,0.33,0.30)+lip*0.37;
    var alpha=1.-smoothstep(0.70-aa,0.85+aa,radius);
    var core=0.43;
    switch in.kind {
        case 1u: { // Exposed bright metal with a dark gouge on one side.
            let glint=1.-smoothstep(0.08,0.53,abs(uv.y+0.11+grit));
            return vec4f(mix(vec3f(0.17,0.18,0.18),vec3f(0.95,0.96,0.93),glint),alpha);
        }
        case 2u: { // Cracks reach beyond the abraded central lip.
            let fissure=1.-smoothstep(0.02,0.14+aa,abs(sin(4.*a+0.32*sin(20.*r))));
            alpha=max(alpha*(1.-smoothstep(0.45,0.8,r)),fissure*(1.-smoothstep(0.75,1.,r)));
            edge=mix(edge,pit,smoothstep(0.42,0.67,r)*fissure);
            core=0.30;
        }
        case 3u: {
            edge=mix(vec3f(0.37,0.16,0.09),vec3f(0.88,0.66,0.43),lip);
            alpha*=1.-0.51*smoothstep(0.44,0.87,r);
            core=0.35;
        }
        case 4u: {
            edge=vec3f(0.86,0.65,0.4)*(0.72+0.18*sin(uv.y*39.+grit)+0.24*lip);
            alpha*=1.-0.42*smoothstep(0.45,0.90,abs(uv.x))*abs(sin(uv.y*27.));
        }
        case 5u: { core=0.51+grit; edge=vec3f(0.53,0.46,0.38)+lip*0.35; }
        default: {}
    }
    return vec4f(mix(pit,edge,smoothstep(core-aa,core+aa,radius)),alpha);
}
