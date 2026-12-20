@group(0) @binding(12) var<uniform> observations:array<vec4u,3907>;
@group(0) @binding(1) var<storage, read> palette: array<u32,256>;
@group(0) @binding(2) var city: texture_3d<u32>;
@group(0) @binding(3) var city_blocks: texture_3d<u32>;
@group(0) @binding(4) var tank: texture_3d<u32>;
@group(0) @binding(5) var tank_blocks: texture_3d<u32>;
@group(0) @binding(6) var color: texture_storage_2d<rgba8unorm,write>;

@group(0) @binding(7) var turret: texture_3d<u32>;
@group(0) @binding(8) var turret_blocks: texture_3d<u32>;

@group(0) @binding(9) var surface:texture_storage_2d<rg32uint,write>;

@group(0) @binding(10) var soldier:texture_3d<u32>;
@group(0) @binding(11) var soldier_blocks:texture_3d<u32>;

fn face_id(n:vec3f)->u32 {
    if n.x!=0. {return select(2u,1u,n.x>0.);}
    if n.y!=0. {return select(4u,3u,n.y>0.);}
    return select(6u,5u,n.z>0.);
}

// Both grids share a rest frame. Transform the ray about the ring, not the
// centre of the barrel's bounding box. All distances remain in voxel units.
fn turret_vector(p:vec3f)->vec3f {
    return vec3f(p.x*cam.turret.y-p.z*cam.turret.x,p.y,p.x*cam.turret.x+p.z*cam.turret.y);
}
fn turret_pos(p:vec3f)->vec3f {
    let ring=vec3f(cam.turret.z,0,cam.turret.w);
    return turret_vector(p-ring)+ring;
}
fn turret_normal(p:vec3f)->vec3f {
    return vec3f(p.x*cam.turret.y+p.z*cam.turret.x,p.y,-p.x*cam.turret.x+p.z*cam.turret.y);
}

fn local_vector(p:vec3f)->vec3f {
    return vec3f(p.x*cam.pose.w-p.z*cam.pose.z,p.y,p.x*cam.pose.z+p.z*cam.pose.w);
}
fn local_position(p:vec3f)->vec3f {
    return local_vector(p-vec3f(cam.pose.x,cam.pivot.w,cam.pose.y))+cam.pivot.xyz;
}
fn world_normal(n:vec3f)->vec3f {
    return vec3f(n.x*cam.pose.w+n.z*cam.pose.z,n.y,-n.x*cam.pose.z+n.z*cam.pose.w);
}

struct Hit {
    t: f32,
    key: u32,
    n: vec3f,
    cell: vec3i,
}

fn face(axis:vec3f,step_dir:vec3f)->vec3f {
    if axis.x>=max(axis.y,axis.z) { return vec3f(-step_dir.x,0,0); }
    if axis.y>=axis.z { return vec3f(0,-step_dir.y,0); }
    return vec3f(0,0,-step_dir.z);
}

// The inspection cut matches both camera and sunlight rays.
fn hidden(v:vec3i)->bool {
    let p=vec3f(v);
    return cam.cut_min.w>0. && p.y>=cam.cut_min.z &&
           all(p.xz>=cam.cut_min.xy) && all(p.xz<cam.cut_max.xy);
}

// Empty 8³ texture cells or empty 16³ bricks may be skipped. Use the
// original line equations, so stepping across a block doesn't accumulate drift.
fn trace(vox:texture_3d<u32>,blocks:texture_3d<u32>,o:vec3f,d:vec3f,limit:f32,world:bool,cut:bool)->Hit {
    let dims=select(vec3f(textureDimensions(vox,0)),vec3f(8000.,select(512.,4608.,has_towers()),8000.),world);
    return trace_region(vox,blocks,o,d,limit,world,cut,vec3i(0),dims);
}

// All atlas offsets are multiples of eight. DDA stays in tile-local space,
// including its exit plane, so an adjacent animation frame cannot cast a hit.
fn trace_region(vox:texture_3d<u32>,blocks:texture_3d<u32>,o:vec3f,d:vec3f,limit:f32,world:bool,cut:bool,offset:vec3i,dims:vec3f)->Hit {
    let miss=Hit(limit,0u,vec3f(0,1,0),vec3i(0));
    let step_dir=select(vec3f(-1),vec3f(1),d>=vec3f(0));
    let lower=min(step_dir,vec3f(0));
    let upper=max(step_dir,vec3f(0));
    let inv=step_dir/max(abs(d),vec3f(1e-8));
    let lo=-o*inv;
    let hi=(dims-o)*inv;
    let a=min(lo,hi);
    let b=max(lo,hi);
    var t=max(0.,max(a.x,max(a.y,a.z)));
    let end=min(limit,min(b.x,min(b.y,b.z)));
    if t>=end {return miss;}
    var n=face(a,step_dir);
    var cell=clamp(floor((o+d*t)*step_dir)*step_dir+lower,vec3f(0),dims-1.);
    // Tied axes advance together. Stop at the exit plane even for a horizontal shadow ray.
    let steps=select(768,20608,world);
    for(var i=0;i<steps;i++){
        if any(cell<vec3f(0)) || any(cell>=dims) {break;}
        let index=vec3i(cell)+offset;
        var span=1.;
        var key=0u;
        if world {
            if index.y>=512 && !upper_region(index) {
                span=256.;
            } else {
                let e=entry_at(index);
                if e==0u { span=16.; }
                else { key=lookup(e,index,u32(cam.world.x)); }
            }
        } else if textureLoad(blocks,index/8,0).r==0u { span=8.; }
        else { key=textureLoad(vox,index,0).r; }
        if key!=0u && !(cut && hidden(index)) {return Hit(t,key,n,index);}
        let base=floor(cell/span)*span;
        let plane=base+upper*span;
        let ts=select((plane-o)*inv,vec3f(1e20),abs(d)<vec3f(1e-8));
        t=min(ts.x,min(ts.y,ts.z));
        if t>=end {break;}
        let crossed=ts<=vec3f(t);
        n=face(-ts,step_dir);
        let inside=clamp(floor((o+d*t)*step_dir)*step_dir+lower,base,base+span-1.);
        cell=select(inside,plane+lower,crossed);
    }
    return miss;
}

fn occupied(vox:texture_3d<u32>,p:vec3i)->f32 {
    if any(p<vec3i(0)) || any(p>=vec3i(textureDimensions(vox,0))) {return 0.;}
    return select(0.,1.,textureLoad(vox,p,0).r!=0u);
}

// Nearby cells just above a face darken recessed windows, tracks and roof steps.
fn contact(vox:texture_3d<u32>,hit:Hit)->f32 {
    let p=hit.cell+vec3i(hit.n);
    let a=vec3i(hit.n.zxy);
    let b=vec3i(hit.n.yzx);
    let count=occupied(vox,p+a)+occupied(vox,p-a)+occupied(vox,p+b)+occupied(vox,p-b);
    return 1.-0.12*count;
}

fn swatch(key:u32)->vec4f {
    return unpack4x8unorm(palette[key]);
}

fn srgb_to_linear(c:vec3f)->vec3f {
    return select(pow((c+0.055)/1.055,vec3f(2.4)),c/12.92,c<=vec3f(0.04045));
}
fn linear_to_srgb(c:vec3f)->vec3f {
    return select(1.055*pow(c,vec3f(1./2.4))-0.055,c*12.92,c<=vec3f(0.0031308));
}

fn noise(at:vec2f)->f32 {
    let p=bitcast<vec2u>(vec2i(floor(at)));
    var h=(p.x*0x9e3779b9u)^(p.y*0x85ebca6bu);
    h=(h^(h>>16u))*0x7feb352du;
    h=(h^(h>>15u))*0x846ca68bu;
    return f32(h^(h>>16u))/4294967296.;
}

fn stripe(distance:f32,half_width:f32,aa:f32)->f32 {
    return 1.-smoothstep(half_width-aa,half_width+aa,abs(distance));
}

// A 6.25 m ring road around a brick station. Ground markings are visual only.
fn ground(pos:vec2f,aa:f32)->vec3f {
    let p=pos-128.;
    let r=length(p);
    let offset=r-86.;
    let street=max(73.-abs(p.x),abs(p.y)-16.);
    let curb=min(abs(offset)-25.,street);
    let angle=atan2(p.y,p.x+0.00001)/6.2831853;
    let grain=noise(pos*1.75);
    let stain=mottling(pos/9.);
    let patchwork=mottling(pos/37.);
    var c=mix(swatch(26u).rgb,swatch(29u).rgb,.62*patchwork+.38*stain);
    if curb<0. {
        // Asphalt wear, broken central stripe, fine edge paint and drains.
        let axis=select(offset,p.y,abs(p.x)>105.&&abs(p.y)<17.);
        c=mix(swatch(35u).rgb,swatch(37u).rgb,0.47+0.12*stain+0.20*patchwork);
        c=worn_asphalt(c,pos,patchwork,grain-.5,aa);
        let wheel=stripe(abs(abs(axis)-12.+stain)-5.7,1.4,aa+.87);
        c=mix(c*(1.-.17*wheel),TRACK_DUST,.42*smoothstep(-6.,0.,curb+grain));
        let inter=abs(p.x)>73.&&abs(p.x)<113.&&abs(p.y)<18.;
        let dash=select(angle*22.,abs(p.x)/24.,abs(p.x)>113.);
        let central=select(0.,stripe(axis,0.53,aa),!inter&&fract(dash)<0.49);
        let edge=stripe(curb+2.2,0.42,aa);
        let crossing=abs(p.x)<8. && p.y>0. && fract((p.y+1.)/5.)<0.56 && curb< -4.;
        let paint=max(max(central,edge),select(0.,1.,crossing));
        let scuff=smoothstep(.26,.57,.68*stain+.32*grain);
        c=mix(c,vec3f(.79,.755,.677),paint*(.24+.49*scuff));
        if curb> -1.45 && abs(fract(angle*16.)-0.5)<0.064 {
            c*=select(0.65,0.37,fract(angle*340.)<0.5);
        }
    }else if curb<7. || all(abs(p)<vec2f(34,30)) || (abs(p.x)<9.&&p.y>0.&&p.y<61.) {
        // Rectangular pavers on the entrance path, staggered cut stone on the curbs.
        var tile=pos/vec2f(6,4);
        if curb<7. && street>7. {
            tile=vec2f(angle*select(66.,108.,offset>0.),curb/3.5);
        }
        c=mix(swatch(49u).rgb,swatch(42u).rgb,0.46+0.29*noise(tile));
        let joint=abs(fract(tile)-0.5);
        c*=1.-0.20*smoothstep(0.442,0.5,max(joint.x,joint.y));
        if curb<1.15 {c=mix(c,swatch(44u).rgb,0.46);}
    }else{
        // Planted strips and occasional small flowers around the entrance.
        if abs(p.x)>11. && abs(p.x)<27. && p.y>31. && p.y<38. {
            c=mix(swatch(24u).rgb,swatch(26u).rgb,stain);
            if grain>.96 {c=vec3f(.64,.53,.32);}
        }
        c*=1.-0.2*stripe(curb-7.,0.6,1.6);
    }
    if curb>7. && !all(abs(p)<vec2f(34,30)) && !(abs(p.x)<9.&&p.y>0.&&p.y<61.) {c=mix(c,terrain_finish(c,26u,vec3f(pos.x,0.,pos.y),aa),.76);}
    return clamp(c*(0.955+grain*0.09),vec3f(0),vec3f(1));
}

// Broad phase in world space. Leaves are transformed about their own pivots.
fn overlaps(bounds:Bounds,o:vec3f,d:vec3f,limit:f32)->bool {
    let inv=select(vec3f(-1),vec3f(1),d>=vec3f(0))/max(abs(d),vec3f(1e-8));
    let t0=(bounds.lo.xyz-o)*inv;
    let t1=(bounds.hi.xyz-o)*inv;
    let a=min(t0,t1);
    let b=max(t0,t1);
    return max(0.,max(a.x,max(a.y,a.z))) < min(limit,min(b.x,min(b.y,b.z)));
}

// One shared infantry atlas and two articulated tank grids. First reject
// each team's bounds, then the individual unit. No duplicated voxel storage.
const FLEET_OWNER = 10u+2u*SIDE_SLOTS;
struct Contact {
    hit: Hit,
    owner:u32,
    unit:u32,
}
// World-space inertial segment poses, shared by scene and shadow rays.
// Each segment's long axis follows its own parent, never bridging a separated joint.
fn articulated_hit(o:vec3f,d:vec3f,limit:f32,unit:u32)->Hit {
    var best=Hit(limit,0u,vec3f(0,1,0),vec3i(0));
    let parents=array<u32,10>(1u,0u,0u,2u,0u,4u,0u,6u,0u,8u);
    for(var j=0u;j<10u;j++) {
        let joint=cam.joints[unit][j];
        if joint.w<0. {continue;}
        let parent=cam.joints[unit][parents[j]];
        let v=joint.xyz-parent.xyz;
        let attached=joint.w<.5 && parent.w>=0. && dot(v,v)>.0001;
        let axis=normalize(select(vec3f(0.,0.,1.),v,attached));
        let radius=select(select(.73,.87,j>=6u),select(1.25,1.73,j==0u),j<2u);
        let half_len=select(select(1.74,2.12,j>=6u),select(1.55,2.86,j==0u),j<2u);
        let a=o-joint.xyz;
        let k=radius*radius/(half_len*half_len)-1.;
        let ad=dot(a,axis);
        let dd=dot(d,axis);
        let b=dot(a,d)+ad*dd*k;
        let aa=1.+dd*dd*k;
        let c=dot(a,a)+ad*ad*k-radius*radius;
        let disc=b*b-aa*c;
        if disc<0. {continue;}
        let t=(-b-sqrt(disc))/aa;
        if t<0. || t>=best.t {continue;}
        let pt=a+t*d;
        let n=normalize(pt+axis*(dot(pt,axis)*k));
        let normal=normalize(round(n*3.));
        var cloth=select(2u,3u,j<=1u);
        if j==1u && n.y < -0.12 {cloth=4u;}
        if (j==7u || j==9u) && dot(pt,axis)>.45 {cloth=1u;}
        best=Hit(t,((j+1u)<<4u)|cloth,normal,vec3i(floor((pt+joint.xyz)*3.)));
    }
    return best;
}
// Eight-wheel demonstrator. Intersect the convex hull by clipping a ray
// against the sloped glacis, shoulder plates and boat-shaped underbody.
fn carrier_hit(o:vec3f,d:vec3f,limit:f32,mount:vec4f)->Hit {
    let planes=array<vec4f,11>(
        vec4f(1,0,0,10),vec4f(-1,0,0,10),vec4f(0,0,-1,23),
        vec4f(0,0,1,24),vec4f(0,1,0,15),vec4f(0,-1,0,-4),
        vec4f(1,.65,0,17),vec4f(-1,.65,0,17),
        vec4f(1,-.86,0,2.6),vec4f(-1,-.86,0,2.6),vec4f(0,1,.5,19.5));
    var enter=0.;
    var leave=limit;
    var normal=vec3f(0,1,0);
    for(var j=0u;j<11u;j++){
        let f=planes[j];
        let den=dot(d,f.xyz);
        let delta=f.w-dot(o,f.xyz);
        if abs(den)<1e-7 {
            if delta<0. {leave=-1.;}
        }else{
            let t=delta/den;
            if den<0. && t>enter {enter=t;normal=f.xyz;}
            if den>0. {leave=min(leave,t);}
        }
    }
    var h=Hit(limit,0u,vec3f(0,1,0),vec3i(0));
    if enter<leave && enter>0. {
        h=Hit(enter,12u,normalize(normal),vec3i(floor(o+d*enter)));
    }
    // Low-profile weapon station, sight, gun, troop roof hatches, fenders.
    let centres=array<vec3f,8>(vec3f(0,16,1),vec3f(0,18,2),vec3f(-2.2,19.5,3),
        vec3f(0,18,12),vec3f(-3,15.4,-12),vec3f(3,15.4,-12),
        vec3f(-9,8.4,0),vec3f(9,8.4,0));
    let sizes=array<vec3f,8>(vec3f(4,1,4),vec3f(3.4,1,3.4),vec3f(.8,.5,1.2),
        vec3f(.36,.36,7),vec3f(2.65,.4,5),vec3f(2.65,.4,5),
        vec3f(2,.37,22),vec3f(2,.37,22));
    let inv=select(vec3f(-1),vec3f(1),d>=vec3f(0))/max(abs(d),vec3f(1e-8));
    let pivot=vec3f(0,0,1);
    let undo=vec2f(-mount.x,mount.y);
    let gun_o=body_rotate(o-pivot,undo)+pivot;
    let gun_d=body_rotate(d,undo);
    let gun_inv=select(vec3f(-1),vec3f(1),gun_d>=vec3f(0))/max(abs(gun_d),vec3f(1e-8));
    for(var j=0u;j<8u;j++){
        let moving=j<4u;
        let start=select(o,gun_o,moving);
        let reciprocal=select(inv,gun_inv,moving);
        let a=(centres[j]-sizes[j]-start)*reciprocal;
        let b=(centres[j]+sizes[j]-start)*reciprocal;
        let lo=min(a,b);
        let hi=max(a,b);
        let t=max(lo.x,max(lo.y,lo.z));
        if t<0. || t>=min(h.t,min(hi.x,min(hi.y,hi.z))) {continue;}
        let n=select(select(vec3f(0,0,1),vec3f(0,1,0),lo.y==t),vec3f(1,0,0),lo.x==t)*(-sign(select(d,gun_d,moving)));
        let norm=select(n,body_rotate(n,mount.xy),moving);
        let lit=j==3u && mount.z>0. && (gun_o+gun_d*t).z>16.;
        h=Hit(t,select(select(13u,1u,j==3u),15u,lit),norm,vec3i(floor(o+d*t)));
    }
    return h;
}

fn carrier_finish(base:vec3f,p:vec3f,n:vec3f,aa:f32,fine:f32)->vec3f {
    let x=abs(p.x);
    let blotch=mottling((p.xz+p.y*vec2f(.34,.55))/6.);
    var c=mix(base*.68,base*1.21,smoothstep(.43,.49,blotch));
    let glass=vec3f(.074,.124,.137);
    if p.y<8. {return c*.58;}
    if n.z< -.9 && p.z< -22. {
        let door=max(x-5.1,abs(p.y-9.8)-4.4);
        c*=1.-.66*stripe(door,.19,aa);
        c*=1.-.5*stripe(x,.12,aa);
        c=mix(c,vec3f(.66,.145,.087),stripe(x-7.,1.,aa)*stripe(p.y-10.,.5,aa));
    }else if abs(n.x)>.65 && p.y<15. {
        let u=fract((p.z+2.)/6.)*6.-3.;
        c*=1.-.5*stripe(abs(u)-2.96,.14,aa);
        c*=1.+fine*.43*stripe(length(vec2f(abs(u)-2.33,p.y-10.6)),.2,aa);
        if abs(p.z)<17. {c=mix(c,glass,stripe(u,1.25,aa)*stripe(p.y-12.9,.49,aa));}
    }else if p.z>9. && p.y<15.1 {
        let port=max(abs(x-3.73)-2.52,abs(p.z-11.65)-1.03);
        c=mix(c,glass,1.-smoothstep(-aa,aa,port));
        c*=1.-.55*stripe(port,.23,aa);
        c=mix(c,vec3f(.86,.76,.56),stripe(x-7.4,.8,aa)*stripe(p.z-21.,.74,aa));
    }else if n.y>.5 {
        c*=1.-.58*stripe(max(abs(x-3.)-2.15,abs(p.z+12.)-4.5),.12,aa);
        c*=1.-.47*stripe(length(p.xz-vec2f(0,2))-2.33,.14,aa);
        if p.z< -18. && x<5. {c*=.74-.37*fine*stripe(fract(p.z*1.4)-.5,.22,aa);}
    }
    if p.y>19. && n.z>.5 {return glass;}
    return c;
}

// Local +Z follows truck heading. Both primary and shadow rays use
// finite cylinders clipped by the two tyre sidewalls. No divisions by zero
// for a straight overhead view or a ray along the axle.
fn fleet_hit(o:vec3f,d:vec3f,limit:f32,kind:f32,mount:vec4f)->Hit {
    let ambulance=kind==2.;
    let apc=kind==3.;
    // Ladder frame, bonnet, cab, glass, visor, load, bumper, raised roof,
    // running boards, six-wheel mudguards, mirrors, bumper and bed rails.
    let centres=array<vec3f,17>(
        vec3f(0,5,0),vec3f(0,8,14),vec3f(0,9,8),vec3f(0,12.7,8),
        vec3f(0,15,8),vec3f(0,11.6,-6),vec3f(0,5,16),vec3f(0,17,-6),
        vec3f(0,4.5,4.6),vec3f(0,6.45,10.5),vec3f(0,6.45,-8.5),
        vec3f(-8,12.9,11),vec3f(8,12.9,11),vec3f(0,13,11),
        vec3f(0,5,-16),vec3f(0,7.4,-6),vec3f(0,10.15,14));
    let halfsize=array<vec3f,17>(
        vec3f(5,1.6,16),vec3f(6,2,2),vec3f(7,1.9,4),vec3f(6.6,2,3.8),
        vec3f(7.2,.45,4.35),vec3f(7.9,4.4,10),vec3f(8,.85,1),vec3f(7.35,1,9.55),
        vec3f(8,.32,1.7),vec3f(8.7,.35,4.5),vec3f(8.7,.35,7.55),
        vec3f(.45,.95,.23),vec3f(.45,.95,.23),vec3f(8,.12,.12),
        vec3f(8,.75,.7),vec3f(8.2,.55,10),vec3f(6.3,.18,2.3));
    let paint=array<u32,17>(1u,2u,2u,3u,2u,4u,8u,4u,8u,2u,2u,1u,1u,1u,8u,2u,2u);
    let inv=select(vec3f(-1),vec3f(1),d>=vec3f(0))/max(abs(d),vec3f(1e-8));
    var best=Hit(limit,0u,vec3f(0,1,0),vec3i(0));
    // At range the cab trim, mirrors and bed rails are subpixel.
    if apc {best=carrier_hit(o,d,limit,mount);}
    let parts=select(select(17u,8u,cam.focus_width_top.z>1152.),0u,apc);
    for(var j=0u;j<parts;j++){
        let c=centres[j];
        let h=halfsize[j];
        var key=paint[j];
        let a=(c-h-o)*inv;
        let b=(c+h-o)*inv;
        let lo=min(a,b);
        let hi=max(a,b);
        let t=max(lo.x,max(lo.y,lo.z));
        if t<0. || t>=min(best.t,min(hi.x,min(hi.y,hi.z))) {continue;}
        let n=select(select(vec3f(0,0,1),vec3f(0,1,0),lo.y==t),vec3f(1,0,0),lo.x==t)*(-sign(d));
        let q=o+t*d-c;
        if j==1u && n.z>.5 {
            if abs(q.x)<3.6 {key=9u;}
            if length(vec2f(abs(q.x)-4.8,q.y))<.86 {key=5u;}
        }
        if j==3u {
            let pillar=select(abs(q.z)>3.45,abs(q.x)>6.2 || abs(q.x)<.21,abs(n.z)>.5);
            if pillar || abs(q.y)>1.72 {key=2u;}
        }
        if key==4u && ambulance {key=6u;}
        if j==14u && abs(q.x)>6. {key=10u;}
        best=Hit(t,key,n,vec3i(floor(q)));
    }
    let a=dot(d.yz,d.yz);
    let radius=select(3.,4.,apc);
    for(var i=0u;i<select(6u,8u,apc);i++){
        let axle=select(array<f32,4>(10.,-5.,-12.,0.)[i/2u],16.5-11.*f32(i/2u),apc);
        let centre=vec3f(select(-1.,1.,(i&1u)==1u)*select(7.5,9.5,apc),radius,axle);
        let s=o-centre;
        let caps=(vec2f(-1.5,1.5)-s.x)*inv.x;
        let cap=min(caps.x,caps.y);
        let proj=dot(s.yz,d.yz);
        let disc=proj*proj-a*(dot(s.yz,s.yz)-radius*radius);
        if disc<0. || cap>=best.t {continue;}
        let side=(-proj-sqrt(disc))/max(a,1e-9);
        let t=max(cap,side);
        let q=s+t*d;
        if t<0. || t>=best.t || t>max(caps.x,caps.y) || dot(q.yz,q.yz)>radius*radius+.001 {continue;}
        let n=select(vec3f(0.,q.yz/radius),vec3f(-sign(d.x),0,0),cap>=side);
        best=Hit(t,select(11u,14u,apc),n,vec3i(floor(q)));
    }
    return best;
}

// Shared cast hub with six bolts on a pressed steel disc.
fn hub_colour(uv:vec2f,base:vec3f,aa:f32)->vec3f {
    let r=length(uv);
    var c=base*(1.04-.33*stripe(r-1.28,.19,aa)+.33*stripe(r-.47,.12,aa));
    let v=abs(uv);
    let bolt=min(distance(v,vec2f(.84,0.)),distance(v,vec2f(.42,.727)));
    return mix(c,vec3f(.61,.576,.47),stripe(bolt,.106,aa)*.8);
}
// Roll about local X, including reverse travel. Inverse rotation attaches
// paint to the spinning wheel while lighting and contact dirt stay upright.
// Only the final visible wheel pays for this, never the shadow or hit test.
fn wheel_colour(apc:bool,p:vec3f,n:vec3f,travel:f32,base:vec3f,pixel:f32)->vec3f {
    let axle=select(select(select(-12.,-5.,p.z> -8.5),10.,p.z>2.),floor(p.z/11.)*11.+5.5,apc);
    let radius=select(3.,4.,apc);
    let scale=3./radius;
    let uv=(p.yz-vec2f(radius,axle))*scale;
    let r=length(uv);
    let aa=max(.025,pixel*scale*.55);
    let fine=1.-smoothstep(.18,.8,pixel*scale);
    var rubber=vec3f(.134,.137,.132);
    if fine==0. {
        return mix(rubber,base,stripe(r,1.74,aa));
    }
    let phase=travel/radius;
    if abs(n.x)>.5 {
        let co=cos(phase);
        let si=sin(phase);
        let q=vec2f(dot(uv,vec2f(co,si)),dot(uv,vec2f(-si,co)));
        rubber*=1.+.34*stripe(r-2.55,.13,aa);
        let hub=hub_colour(q,base,aa);
        // A worn witness stripe crosses the rim and bead. Unlike repeated
        // bolts it reads as a single turn, even at low frame rates.
        let mark=stripe(q.x-1.73,.48,aa)*stripe(q.y,.155,aa);
        let side=mix(rubber,hub,stripe(r,1.74,aa));
        return mix(side,vec3f(.74,.65,.415),.84*mark*fine);
    }
    // Twenty-four angled tread blocks meet on the tyre centreline.
    let lateral=abs(abs(p.x)-select(7.5,9.5,apc));
    let rib=fract((atan2(uv.y,uv.x)-phase)*3.81971863+.52*lateral);
    let groove=stripe(rib-.5,.16,aa*1.27324);
    return rubber*(1.+fine*(.19-.58*groove));
}
fn fleet_colour(k:u32,red:bool,p:vec3f,n:vec3f,pixel:f32,travel:f32)->vec3f {
    let base=select(vec3f(.27,.31,.217),vec3f(.415,.32,.23),red);
    let aa=max(.025,pixel*.55);
    let fine=1.-smoothstep(.18,.8,pixel);
    let grain=noise(p.xz*4.+p.y*vec2f(2.9,5.1))-.5;
    var c=base;
    if k==12u || k==13u {
        c=carrier_finish(base,p,n,aa,fine);
    }else if k==11u || k==14u {
        c=wheel_colour(k==14u,p,n,travel,base,pixel);
    }else if k==4u || k==6u {
        let uv=select(select(p.zy+vec2f(6.,-12.),p.xy-vec2f(0.,12.),abs(n.z)>.5),p.xz+vec2f(0.,6.),n.y>.5);
        // Local panels are shaded once per visible hit, never in the shadow cast.
        let roof=n.y>.5;
        let rear=n.z < -.5;
        let side=abs(n.x)>.5;
        let edge=abs(uv.x);
        if k==6u {
            // Off-white insulated module. Keep the medical mark clear at tactical zoom.
            let shape=max(max(edge,abs(uv.y))-3.1,min(edge,abs(uv.y))-.98);
            let enamel=vec3f(.732,.723,.642);
            let teal=vec3f(.055,.375,.349);
            c=mix(enamel,teal,1.-smoothstep(-aa,aa,shape));
            if !roof {
                c=mix(c,teal,.84*stripe(p.y-8.57,.53,aa));
            }
            if pixel<1. {
                if roof {
                    // Paired recessed vents, with raised lips and dark fins.
                    let vent=max(edge-2.35,abs(abs(uv.y)-6.55)-1.28);
                    c*=1.-.48*stripe(vent,.19,aa);
                    c*=1.+.17*stripe(vent-.32,.12,aa);
                    c*=1.-stripe(vent+.73,.54,aa)*(.19+.36*fine*stripe(fract(p.z*1.6)-.5,.16,aa));
                    c*=1.-.26*stripe(edge-6.84,.15,aa);
                }else if side || rear {
                    let frame=select(8.4,6.9,rear);
                    let panel=max(edge-frame,abs(p.y-11.88)-3.78);
                    c*=1.-.48*stripe(panel,.1,aa);
                    if rear {
                        c*=1.-.68*stripe(p.x,.12,aa);
                        c=mix(c,base,.95*stripe(edge-6.84,.42,aa)*stripe(abs(p.y-12.)-2.3,.36,aa));
                        c*=1.-.7*stripe(edge-.69,.16,aa)*stripe(p.y-10.1,.71,aa);
                    }else{
                        let window=max(abs(edge-6.07)-1.61,abs(p.y-13.31)-1.19);
                        let glass=mix(vec3f(.089,.127,.13),vec3f(.35,.44,.46),smoothstep(12.,14.6,p.y));
                        c=mix(c,glass,1.-smoothstep(-aa,aa,window));
                        c*=1.-.7*stripe(window,.18,aa);
                    }
                }
            }
        }else{
            // Canvas stretched over hoops, with two broad cargo webbing straps.
            let run=select(p.z+6.,p.x,abs(n.z)>.5);
            let rib=(fract(run/4.+.5)-.5)*4.;
            let sag=abs(rib)*.17;
            let belt=abs(run)-5.8;
            c=base*1.16*(1.-.26*stripe(rib,.2,aa)+.13*stripe(rib-.35,.14,aa));
            if !roof {c*=1.-.34*stripe(p.y-9.6+sag,.14,aa);}
            if side || roof {
                c=mix(c,base*.51,stripe(belt,.44,aa));
                if pixel<1. {
                    c*=1.+.43*stripe(abs(belt)-.32,.071,aa)*fine;
                    if side {
                        let clasp=max(abs(belt)-.52,abs(p.y-9.05)-.66);
                        c=mix(c,vec3f(.58,.514,.36),stripe(clasp,.15,aa));
                        c*=1.-.56*stripe(abs(rib)-.86,.17,aa)*stripe(p.y-8.75,.62,aa);
                    }else{
                        c*=1.-.36*stripe(edge-6.92,.18,aa);
                    }
                }
            }else if rear {
                let flap=max(edge-5.19,p.y-15.05);
                c*=1.-.55*stripe(flap,.17,aa);
                c*=1.-.32*stripe(p.x,.15,aa);
            }
        }
    }else if k==3u {
        c=mix(vec3f(.101,.149,.16),vec3f(.275,.356,.38),smoothstep(11.,15.,p.y));
        if n.z>.5 {
            c*=1.-.62*stripe(p.y-11.9-.25*(abs(p.x)-3.),.09,aa)*stripe(abs(p.x)-3.,2.2,aa);
        }
    }else if k==2u && n.y>.5 && pixel<1. {
        // Pressed steel cab roof and bonnet service panels.
        if p.y>15. {
            let die=max(abs(p.x)-6.13,abs(p.z-8.)-3.37);
            c*=1.-.37*stripe(die,.16,aa);
            c*=1.+.14*stripe(die+.34,.12,aa);
            c*=1.-.19*stripe(abs(p.x)-3.2,.26,aa)*stripe(p.z-8.,2.87,aa);
        }else if p.z>12. && p.y>10. {
            c*=1.-.37*stripe(p.x,.12,aa);
            c*=1.-.56*fine*stripe(fract(p.x*1.43)-.5,.22,aa)*stripe(abs(p.x)-3.2,1.98,aa)*stripe(p.z-13.94,.94,aa);
        }
    }else if k==2u && abs(n.x)>.5 && p.z>4. && p.z<12. {
        c*=1.-.56*stripe(abs(p.z-8.)-3.56,.08,aa);
        if abs(p.y-10.)<.18 && abs(p.z-5.8)<.72 {c=vec3f(.14);}
    }else if k==9u {
        c=vec3f(.094)+vec3f(.205)*stripe(fract(p.x*1.55)-.5,.14,aa)*fine;
    }else if k==1u || k==8u {c=select(vec3f(.108),base*.68,k==8u);}
    else if k==5u {return vec3f(.97,.85,.58);}
    else if k==10u {return vec3f(.62,.155,.085);}
    let dirt=(1.-smoothstep(2.,10.,p.y))*(.21+grain*.19);
    return mix(c*(1.+grain*fine*.13),TRACK_DUST,dirt);
}
fn unit_cast(o:vec3f,ray:vec3f,limit:f32)->Contact {
    var nearest=Contact(Hit(limit,0u,vec3f(0,1,0),vec3i(0)),0u,0u);
    for(var team=0u;team<2u;team++){
        if !overlaps(cam.boxes[team],o,ray,nearest.hit.t) {continue;}
        for(var i=team*SIDE_SLOTS;i<team*SIDE_SLOTS+SIDE_SLOTS;i++){
            let u=cam.bodies[i];
            if u.pos.w==0. {continue;}
            if u.pos.w==4. {
                if cam.world.w>1. {continue;}
                let box=Bounds(vec4f(u.pos.xyz-vec3f(u.sc.z),0.),vec4f(u.pos.xyz+vec3f(u.sc.z),0.));
                if overlaps(box,o,ray,nearest.hit.t) {
                    let piece=articulated_hit(o,ray,nearest.hit.t,i);
                    if piece.key!=0u {nearest=Contact(piece,10u+i,i);}
                }
                continue;
            }
            let vehicle=u.pos.w==2.;
            let r=select(15.,54.,vehicle);
            let h=select(14.,24.,vehicle);
            let box=Bounds(vec4f(u.pos.xyz-vec3f(r,0.,r),0.),vec4f(u.pos.xyz+vec3f(r,h,r),0.));
            if !overlaps(box,o,ray,nearest.hit.t){continue;}
            let dir=body_rotate(ray,vec2f(-u.sc.x,u.sc.y));
            let local=body_rotate(o-u.pos.xyz,vec2f(-u.sc.x,u.sc.y));
            if vehicle {
                let origin=local+cam.pivot.xyz;
                let body=trace(tank,tank_blocks,origin,dir,nearest.hit.t,false,false);
                if body.key!=0u{nearest=Contact(body,team*2u+1u,i);}
                let ring=vec3f(cam.turret.z,0.,cam.turret.w);
                let undo=vec2f(-u.sc.z,u.sc.w);
                let gun=trace(turret,turret_blocks,body_rotate(origin-ring,undo)+ring,body_rotate(dir,undo),nearest.hit.t,false,false);
                if gun.key!=0u{nearest=Contact(gun,team*2u+2u,i);}
            }else{
                let column=i32(u.sc.z);
                let tile=vec3i(column%5*24,i32(u.sc.w)*48,column/5*80);
                let q=local*3.+vec3f(12,0,32);
                let person=trace_region(soldier,soldier_blocks,q,dir*3.,nearest.hit.t,false,false,tile,vec3f(24,48,80));
                if person.key!=0u{nearest=Contact(person,10u+i,i);}
            }
        }
    }
    for(var i=0u;i<6u;i++){
        let van=cam.fleet[i];
        if van.pos.w==0. {break;}
        let r=select(20.,27.,van.pos.w==3.);
        let box=Bounds(vec4f(van.pos.xyz-vec3f(r,0,r),0.),vec4f(van.pos.xyz+vec3f(r,20,r),0.));
        if !overlaps(box,o,ray,nearest.hit.t){continue;}
        let undo=vec2f(-van.sc.x,van.sc.y);
        let part=fleet_hit(body_rotate(o-van.pos.xyz,undo),body_rotate(ray,undo),nearest.hit.t,van.pos.w,cam.mounts[u32(van.sc.z)]);
        if part.key!=0u {nearest=Contact(part,FLEET_OWNER+i,i);}
    }
    return nearest;
}
fn uniform_colour(key:u32,team:u32)->vec3f{
    switch (key&15u){
        case 1u:{return vec3f(.115,.121,.12);}
        case 2u:{return select(vec3f(.285,.34,.255),vec3f(.425,.36,.286),team==1u);}
        case 3u:{return select(vec3f(.405,.442,.297),vec3f(.48,.422,.328),team==1u);}
        case 4u:{return vec3f(.65,.485,.357);}
        case 5u:{return select(vec3f(.26,.49,.49),vec3f(.62,.31,.22),team==1u);}
        case 7u:{return vec3f(.135,.15,.145);}
        case 8u:{return vec3f(.36,.235,.155);}
        case 9u,10u:{return select(vec3f(.285,.34,.255),vec3f(.425,.36,.286),team==1u);}
        default:{return vec3f(.25,.246,.181);}
    }
}

// Coordinates are local to the soldier in 1/24 metre atlas samples. No
// texture reads, depth changes or shading work on the shadow path.
fn kit_finish(base:vec3f,k:u32,q:vec3f,n:vec3f,footprint:f32)->vec3f {
    let uv=select(select(q.xy,q.zy,abs(n.x)>.5),q.zx,abs(n.y)>.5);
    let fine=1.-smoothstep(.065,.24,footprint);
    let broad=1.-smoothstep(.36,1.2,footprint);
    if k==7u {
        // Blued steel with brighter rubbed upper edges and machining strokes.
        let polish=mottling(uv*vec2f(.62,4.));
        let bevel=1.-smoothstep(.014,.07+footprint*.5,.5-abs(fract(uv.y)-.5));
        let worn=fine*polish*bevel;
        return mix(base*vec3f(.89,.98,1.09),vec3f(.44,.46,.45),worn*.72)
             +vec3f(.032)*max(n.y,0.)*broad;
    }
    if k==8u {
        // Grain runs along the stock (+Z), with a slow variation across it.
        let grain=mottling(vec2f(q.z*.42,(q.y+.29*q.x)*4.+.72*sin(q.z*.53)));
        return base*(1.+.42*fine*(grain-.5));
    }
    if k==1u {
        let mud=(1.-smoothstep(.35,2.8,q.y))*(.13+.37*mottling(uv*1.6));
        return mix(base,TRACK_DUST,broad*mud);
    }
    if k==2u || k==3u || k==6u {
        let weave=select(dot(uv,vec2f(1.,.63)),uv.y,k==6u);
        let twill=sin(weave*13.6)*fine;
        let fold=mottling(uv*vec2f(.44,1.18)+vec2f(0.,uv.x*.32));
        let textile=base*(1.+.066*twill+.245*broad*(fold-.5));
        let dust=(1.-smoothstep(1.,11.,q.y))*.24*broad;
        return mix(textile,TRACK_DUST,dust);
    }
    return base;
}

fn blocked(start:vec3f,sun:vec3f)->bool {
    if cam.world.w>0. {
        if unit_cast(start,sun,140.).owner!=0u{return true;}
    }else if overlaps(cam.boxes[0],start,sun,640.) {
        if overlaps(cam.boxes[1],start,sun,640.) && trace(tank,tank_blocks,local_position(start),local_vector(sun),640.,false,false).key!=0u {return true;}
        if overlaps(cam.boxes[2],start,sun,640.) && trace(turret,turret_blocks,turret_pos(local_position(start)),turret_vector(local_vector(sun)),640.,false,false).key!=0u {return true;}
    }
    let reach=select(640.,4608./max(sun.y,.001),cam.world.x>0. && has_towers());
    return trace(city,city_blocks,start,sun,reach,cam.world.x>0.,cam.cut_min.w>0.).key!=0u;
}

fn map_contact(hit:Hit,impact:vec3f,pixel:f32)->f32 {
    let p=hit.cell+vec3i(hit.n);
    let a=vec3i(hit.n.zxy);
    let b=vec3i(hit.n.yzx);
    let s=u32(cam.world.x);
    let around=vec4u(map_voxel(p+a,s),map_voxel(p-a,s),map_voxel(p+b,s),map_voxel(p-b,s));
    // Shape the same four occlusion taps into a crevice at each inside corner.
    let offset=impact-vec3f(hit.cell)-.5;
    let edge=vec4f(dot(offset,vec3f(a)),dot(offset,-vec3f(a)),dot(offset,vec3f(b)),dot(offset,-vec3f(b)));
    let close=smoothstep(vec4f(-.43),vec4f(.52),edge);
    let amount=mix(.04+.17*close*close,vec4f(.108),smoothstep(.22,.97,pixel));
    return 1.-dot(select(vec4f(0),amount,around!=vec4u(0)),vec4f(1));
}

@compute @workgroup_size(8,8)
fn main(@builtin(global_invocation_id) gid:vec3u){
    let dims=textureDimensions(color);
    if any(gid.xy>=dims) {return;}
    let pixel=cam.focus_width_top.z/f32(dims.x);
    let uv=(vec2f(gid.xy)+0.5+cam.jitter.xy-vec2f(dims)*0.5)*pixel;
    let yaw=cam.angles.xy;
    let right=vec2f(yaw.y,-yaw.x);
    let floor_xz=cam.focus_width_top.xy+right*uv.x+yaw*(uv.y/cam.angles.z);
    let ray=vec3f(-yaw.x*cam.angles.w,-cam.angles.z,-yaw.y*cam.angles.w);
    let world=cam.world.x>0.;
    let max_t=cam.focus_width_top.w/cam.angles.z;
    let o=vec3f(floor_xz.x,cam.world.y,floor_xz.y)-ray*((cam.focus_width_top.w-cam.world.y)/cam.angles.z);
    var hit=trace(city,city_blocks,o,ray,max_t,world,true);
    var on_tank=false;
    var on_turret=false;
    var mobile=0u;
    var unit_index=0u;
    if cam.world.w>0. {
        let actor=unit_cast(o,ray,hit.t);
        mobile=actor.owner;
        if mobile!=0u {hit=actor.hit;unit_index=actor.unit;}
    }else if overlaps(cam.boxes[0],o,ray,hit.t) {
        if overlaps(cam.boxes[1],o,ray,hit.t) {
            let vehicle=trace(tank,tank_blocks,local_position(o),local_vector(ray),hit.t,false,false);
            on_tank=vehicle.key!=0u;
            if on_tank {hit=vehicle;}
        }
        if overlaps(cam.boxes[2],o,ray,hit.t) {
            let gun=trace(turret,turret_blocks,turret_pos(local_position(o)),turret_vector(local_vector(ray)),hit.t,false,false);
            on_turret=gun.key!=0u;
            if on_turret {hit=gun;}
        }
    }
    if cam.world.z>0. || cam.jitter.z>0. {
        let owner=select(select(mobile,1u,on_tank),2u,on_turret);
        let info=select(0u,owner*8u+face_id(hit.n),hit.key!=0u);
        textureStore(surface,vec2i(gid.xy),vec4u(bitcast<u32>(hit.t),info,0u,0u));
    }
    if world && (hit.key==0u || (cam.cut_max.w>0. && any(abs((o+ray*hit.t).xz-vec2f(4000.))>vec2f(2000.)))) {
        textureStore(color,vec2i(gid.xy),vec4f(.105,.143,.155,1.));
        return;
    }
    let p=o+ray*hit.t;
    var n=hit.n;
    var ao=1.;
    var diffuse=vec3f(0.);
    var rough=0.9;
    if hit.key==0u {
        diffuse=ground(floor_xz,clamp(pixel,0.16,0.73));
        let local=local_position(p)-cam.pivot.xyz;
        let gap=length(max(abs(local.xz)-vec2f(13,25),vec2f(0.)));
        ao=0.54+0.46*smoothstep(0.,6.,gap);
        let foot=vec3i(floor(vec3f(floor_xz.x,0.,floor_xz.y)));
        let a=vec3i(2,0,0);
        let b=vec3i(0,0,2);
        ao*=1.-0.11*(occupied(city,foot+a)+occupied(city,foot-a)+occupied(city,foot+b)+occupied(city,foot-b));
    }else{
        let material=swatch(hit.key);
        diffuse=material.rgb;
        rough=material.a;
        if mobile>=FLEET_OWNER {
            let van=cam.fleet[unit_index];
            n=body_rotate(n,van.sc.xy);
            let local=body_rotate(p-van.pos.xyz,vec2f(-van.sc.x,van.sc.y));
            diffuse=fleet_colour(hit.key,van.sc.z>0.,local,hit.n,pixel,van.sc.w);
            if hit.key==15u {diffuse=vec3f(4.,1.7,.35);}
            rough=select(.78,.19,hit.key==3u);
        } else if mobile!=0u {
            let pose=cam.bodies[unit_index];
            if mobile>=10u{
                diffuse=uniform_colour(hit.key,unit_index/SIDE_SLOTS);
                rough=.85;
                if pose.pos.w==4. {
                    ao=.86;
                    diffuse*=.85;
                } else {
                    ao=contact(soldier,hit);
                    let k=hit.key&15u;
                    rough=select(rough,.31,k==7u);
                    rough=select(rough,.59,k==8u || k==1u);
                    if pixel<.4 {
                        let local=body_rotate(p-pose.pos.xyz,vec2f(-pose.sc.x,pose.sc.y));
                        let footprint=3.*pixel/max(.2,abs(dot(body_rotate(hit.n,pose.sc.xy),ray)));
                        if footprint<1.2 {
                            diffuse=kit_finish(diffuse,k,local*3.,hit.n,footprint);
                        }
                    }
                    let part=hit.key>>4u;
                    if part>0u && (u32(cam.joints[unit_index][0].w)&(1u<<(part-1u)))!=0u {
                        diffuse=mix(diffuse,vec3f(.21,.096,.062),.46);
                    }
                }
            }else{
                if mobile==2u || mobile==4u {
                    n=body_rotate(n,pose.sc.zw);
                    ao=contact(turret,hit);
                }else{ao=contact(tank,hit);}
                if unit_index==2u*SIDE_SLOTS-1u{diffuse=mix(diffuse,vec3f(.365,.328,.26),.33);}
            }
            n=body_rotate(n,pose.sc.xy);
        }else if on_turret {
            n=world_normal(turret_normal(hit.n));
            ao=contact(turret,hit);
        }else if on_tank {
            n=world_normal(hit.n);
            ao=contact(tank,hit);
        }else if world {
            ao=map_contact(hit,p,pixel);
        }else{
            ao=contact(city,hit);
        }
        if on_turret || on_tank || (mobile>0u && mobile<10u) {
            var local=local_position(p);
            if mobile!=0u {
                let body=cam.bodies[unit_index];
                local=body_rotate(p-body.pos.xyz,vec2f(-body.sc.x,body.sc.y))+cam.pivot.xyz;
                if mobile==2u || mobile==4u {
                    let pivot=vec3f(cam.turret.z,0.,cam.turret.w);
                    local=body_rotate(local-pivot,vec2f(-body.sc.z,body.sc.w))+pivot;
                }
            } else if on_turret {local=turret_pos(local);}
            if pixel<2. {
                var travel=0.;
                if mobile==1u || mobile==3u {
                    let tracks=cam.joints[unit_index][1].xy;
                    travel=select(tracks.x,tracks.y,local.x>14.);
                }
                diffuse=vehicle_finish(diffuse,hit.key,local,hit.n,pixel,travel);
            }
        }else if mobile==0u {
            if hit.key<=37u {
                diffuse=terrain_finish(diffuse,hit.key,p,pixel);
            }else if hit.key<=87u && pixel<2. {
                diffuse=masonry(diffuse,hit.key,p,hit.n,pixel);
            }
        }
        // Stable tiny changes between adjoining bricks and plates, including moving ones.
        diffuse*=0.973+0.054*noise(vec2f(hit.cell.xz)+f32(hit.cell.y)*vec2f(7.,13.));
    }
    let sun=normalize(ART_SUN);
    let cosine=max(0.,dot(n,sun));
    var visibility=1.;
    if cosine>0. && blocked(p+n*0.005,sun){visibility=0.;}
    // Cool skylight from above and warmer reflected ground light at grazing angles.
    let skylight=mix(ART_BOUNCE,ART_SKY,clamp(.58+.42*n.y,0.,1.));
    let keylight=ART_DIRECT*cosine*visibility;
    let half_angle=normalize(sun-ray);
    let sheen=pow(max(0.,dot(half_angle,n)),mix(62.,8.,rough))*(1.-rough)*0.18;
    let albedo=srgb_to_linear(diffuse);
    // Keep recesses cool, retaining warm direct light on exposed faces.
    var linear=albedo*(skylight*ao*ao+keylight*mix(.70,1.,ao))+sheen*visibility*cosine;
    let luma=dot(linear,vec3f(.2126,.7152,.0722));
    linear=mix(vec3f(luma),linear,.90);
    // Aerial perspective at strategic zoom only; visibility still applied last.
    let haze=.085*smoothstep(450.,4200.,cam.focus_width_top.z);
    linear=mix(linear,ART_SKY*.52,haze);
    // The ray terminates at the nearest surface. Billows behind that depth are hidden.
    let field=cam.embers[0];
    for(var i=1u;i<=u32(field.x);i++){
        let emitter=cam.embers[i];
        let base=emitter.xyz;
        let scale=emitter.w;
        let delta=base-p;
        let phase=field.y*6.+f32(i)*3.7;
        let flicker=.89+.11*sin(phase*2.7);
        let d2=dot(delta,delta);
        if d2<1600. {
            let hot=delta+vec3f(0.,scale,0.);
            let facing=clamp(dot(n,hot)*inverseSqrt(1.+dot(hot,hot)),0.,1.);
            linear+=albedo*vec3f(2.7,.75,.14)*scale*(.15+.85*facing)*flicker/(1.+.022*d2);
        }
        let center=base+vec3f(0.,scale*1.4,0.);
        let distance_on_ray=dot(center-o,ray);
        let relative=o+ray*min(hit.t,distance_on_ray)-center;
        if dot(relative,relative)>scale*scale*48. { continue; }
        // Integrate a compact turbulent flame column at three depths.
        var flame=0.;
        for(var j=-1;j<=1;j++){
            let travel=min(hit.t,distance_on_ray+scale*f32(j));
            var q=(o+travel*ray-base)/scale;
            q.x-=.14*q.y+.2*sin(phase+q.y*1.3);
            let swirl=vec2f(q.x*3.+q.z,q.y*2.-1.5*phase);
            let grain=.28*sin(swirl.x+sin(swirl.y))*sin(swirl.y+q.z*4.)+.07*sin(q.x*15.+q.z*8.-q.y*6.+phase);
            let edge=1.-length(q.xz)*.81+grain;
            let height=q.y*(.255+.064*sin(phase+q.x*3.));
            flame=max(flame,(edge-height)*smoothstep(-.4,.25,q.y));
        }
        linear+=vec3f(3.3,1.3*flame,.28*flame*flame)*flame*flicker;
    }
    // Roll bright highlights off smoothly while leaving low values alone.
    let excess=max(linear-vec3f(.68),vec3f(0.));
    linear=min(linear,vec3f(.68))+excess/(vec3f(1.)+excess*3.125);
    let vignette=1.-0.10*dot(uv,uv)/(cam.focus_width_top.z*cam.focus_width_top.z);
    var output_rgb=linear_to_srgb(max(vec3f(0.),linear*vignette));
    if cam.world.w>=1. {
        let cell=vec2u(clamp(p.xz/32.,vec2f(0.),vec2f(249.)));
        let k=cell.x+250u*cell.y;
        let flag=(observations[k/16u][(k/4u)%4u]>>((k%4u)*8u))&255u;
        if mobile==0u && (flag&3u)<2u {
            let gray=dot(output_rgb,vec3f(.2126,.7152,.0722));
            let tint=mix(vec3f(gray),output_rgb,.37)*vec3f(.78,.9,1.);
            output_rgb=tint*select(.36,.69,(flag&3u)==1u);
        }
        if (flag&4u)!=0u && (cam.jitter.z==0. || (flag&3u)<2u || any(abs(p.xz-cam.focus_width_top.xy)>vec2f(124.))) {
            let mist=select(.55+.26*noise(floor(p.xz/4.)),.32,cam.world.w>1.);
            output_rgb=mix(output_rgb,vec3f(.68,.71,.69),mist);
        }
    }
    textureStore(color,vec2i(gid.xy),vec4f(output_rgb,1.));
}
