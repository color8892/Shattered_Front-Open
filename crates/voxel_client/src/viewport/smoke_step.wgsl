// XYZ velocity in cells / tick, W extinction. Four world voxels per grid cell.
@group(0) @binding(1) var<uniform> field:array<vec4f,2>;
@group(0) @binding(2) var seed:texture_3d<f32>;
@group(0) @binding(3) var history:texture_3d<f32>;
@group(0) @binding(4) var linear_filter:sampler;
@group(0) @binding(5) var next_state:texture_storage_3d<rgba16float,write>;

@compute @workgroup_size(4,4,4)
fn evolve(@builtin(global_invocation_id) gid:vec3u) {
    let dims=vec3f(textureDimensions(history,0));
    let id=vec3i(gid);
    let p=field[0].xyz+(vec3f(gid)+.5)*4.;
    let slots=u32(cam.world.x);
    let source=textureLoad(seed,id,0).r;
    let uv=(p-field[1].xyz)/(4.*dims);
    var old=vec4f(0.);
    let dt=field[0].w;
    if field[1].w>=0. && all(uv>vec3f(.02)) && all(uv<vec3f(.98)) {
        let velocity=textureSampleLevel(history,linear_filter,uv,0.).xyz;
        let back=uv-velocity*dt/dims;
        old=textureSampleLevel(history,linear_filter,back,0.);
        if old.w>.001 && map_voxel(vec3i(p-velocity*2.*dt),slots)!=0u { old=vec4f(0.); }
    }
    if max(source,old.w)<.002 || map_voxel(vec3i(p),slots)!=0u {
        textureStore(next_state,id,vec4f(0.)); return;
    }
    // Orthogonal sinusoidal modes produce coherent curls instead of pixel noise.
    let a=p*.15+vec3f(.033,-.11,.061)*abs(field[1].w);
    let curl=sin(a.yzx)+cos(a.zxy);
    var v=mix(old.xyz,vec3f(.058,.135+.13*old.w,0.)+.087*curl,.24*dt);
    let obstacle=vec3i(p+sign(v)*min(abs(v)*18.,vec3f(4.)));
    if map_voxel(obstacle,slots)!=0u {v=vec3f(-v.z*.54,.16,v.x*.54);}
    let rho=max(source,old.w*(1.-.039*dt));
    textureStore(next_state,id,vec4f(v,rho));
}
