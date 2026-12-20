// Coordinates in 12.5 cm cells. Empty bricks skip to the next 2 m boundary.
@group(0) @binding(0) var<storage,read> grid:array<u32>;
@group(0) @binding(1) var<storage,read> bricks:array<u32>;
@group(0) @binding(2) var<storage,read_write> pixels:array<u32>;
@group(0) @binding(3) var<uniform> camera:vec4f;

fn sample_cell(p:vec3u)->u32{
    let b=p/16u;
    let key=grid[b.x+500u*(b.z+500u*b.y)];
    if(key==0u){return 0u;}
    let i=p.x%16u+16u*(p.z%16u+16u*(p.y%16u));
    let word=bricks[(key-1u)*1024u+i/4u];
    return 1u+((word>>(8u*(i%4u)))&255u);
}

fn trace(origin:vec3f,dir:vec3f)->vec4f{
    let inv=1.0/dir;
    let upper=select(vec3f(0),vec3f(1),dir>vec3f(0));
    var p=origin;
    var normal=vec3f(0,1,0);
    for(var i=0;i<384;i++){
        if(p.y<0.0||p.y>=128.0||any(p.xz<vec2f(0))||any(p.xz>=vec2f(8000))){break;}
        let v=sample_cell(vec3u(p));
        if(v>1u){return vec4f(normal,f32(v-1u));}
        let step=select(1.0,16.0,v==0u);
        let t=((floor(p/step)+upper)*step-p)*inv;
        let d=min(t.x,min(t.y,t.z));
        normal=select(vec3f(0),-sign(dir),t<=vec3f(d));
        p+=dir*(d+0.0015);
    }
    return vec4f(0);
}
@compute @workgroup_size(8,8)
fn main(@builtin(global_invocation_id) id:vec3u){
    let uv=(vec2f(id.xy)+0.5-vec2f(960,540))/1920.0;
    let view=normalize(vec3f(cos(camera.z),-0.93,sin(camera.z)));
    let right=normalize(cross(view,vec3f(0,1,0)));
    let far=normalize(vec3f(view.x,0,view.z));
    let ground=vec3f(camera.x,0,camera.y)+abs(camera.w)*(uv.x*right-uv.y*far/abs(view.y));
    let start=ground+view*(127.98/view.y);
    let hit=trace(start,view);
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
    }else if((all(abs(ground.xz-4000.0)<vec2f(850))||abs(abs(ground.x-4000.0)-1680.0)<16.0)&&trace(ground+vec3f(0,0.1,0),normalize(vec3f(-0.65,1,-0.35))).w>0.0){
        col*=vec3f(0.64,0.69,0.76);
    }
    pixels[id.x+1920u*id.y]=pack4x8unorm(vec4f(col,1));
}
