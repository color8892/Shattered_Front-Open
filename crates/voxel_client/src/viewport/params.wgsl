const SIDE_SLOTS = TEAM_SLOTSu;
struct UnitPose {pos:vec4f, sc:vec4f}
// One grid unit = 0.125 m. Y points up. The vehicle has its own rigid local grid.
struct Bounds { lo:vec4f, hi:vec4f }
struct Parameters {
    focus_width_top: vec4f,
    angles: vec4f, // sin(yaw), cos(yaw), sin(pitch), cos(pitch)
    pose: vec4f,   // X, Z, sin(heading), cos(heading)
    pivot: vec4f, // xyz local origin, w ground elevation under the vehicle
    previous_pose: vec4f,
    jitter: vec4f,
    turret: vec4f, // relative sin/cos and ring centre in hull coordinates
    world: vec4f, // page slots (zero in the inspection scene), focus elevation
    cut_min:vec4f, // xz start, cutaway_y, enabled
    cut_max:vec4f, // xz end
    boxes:array<Bounds,3>,
    bodies:array<UnitPose,2u*SIDE_SLOTS>,
    fleet:array<UnitPose,6>,
    mounts:array<vec4f,2>,
    embers:array<vec4f,9>,
    joints:array<array<vec4f,10>,2u*SIDE_SLOTS>,
}

@group(0) @binding(0) var<uniform> cam: Parameters;

fn body_rotate(v:vec3f,sc:vec2f)->vec3f {
    return vec3f(sc.y*v.x+sc.x*v.z,v.y,sc.y*v.z-sc.x*v.x);
}
