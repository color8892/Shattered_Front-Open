// Surface finish, in voxel units (8 per metre). Only the closest visible hit
// reaches this stage. Keep palette semantics, collision and DDA unchanged.
const FIELD_DRY=vec3f(.52,.455,.315);
const FIELD_GREEN=vec3f(.237,.289,.182);
const LIMESTONE=vec3f(.56,.526,.46);
const TRACK_DUST=vec3f(.42,.347,.254);

// Two world scales with continuous transitions instead of coloured squares.
fn mottling(st:vec2f)->f32 {
    let f=fract(st);
    let t=f*f*(3.-2.*f);
    let q=floor(st);
    return mix(mix(noise(q),noise(q+vec2f(1,0)),t.x),
               mix(noise(q+vec2f(0,1)),noise(q+vec2f(1,1)),t.x),t.y);
}

// Solid, stable details on the nearest surface only. No world texture reads.
fn worn_asphalt(base:vec3f,st:vec2f,broad:f32,grain:f32,texel:f32)->vec3f {
    let faded=1.-smoothstep(.55,3.5,texel);
    let seal=mottling(st/10.);
    let seal_mix=smoothstep(.42,.55,seal*.65+broad*.35);
    let binder=mix(vec3f(.205,.212,.216),vec3f(.323,.318,.295),seal_mix);
    var road=mix(base,binder,.67)*(.86+.24*broad+.25*grain);
    // Fine cuts in the sealant. Fade as the projected line gets subpixel.
    if texel<.65 {
        let seam=stripe(seal-.51+.055*(broad-.5),.009,.006+.06*texel);
        road*=1.-.32*seam*smoothstep(.39,.69,broad)*(1.-smoothstep(.13,.65,texel));
    }
    return road*(1.+.09*faded*(seal-.5));
}

// Camera-independent clumps. Two blades share one seed and lean apart.
fn field_cover(st:vec2f,tone:f32,texel:f32)->f32 {
    if texel>=.72 {return 0.;}
    let uv=st*vec2f(.52,.39);
    let r=noise(uv);
    let q=fract(uv)-vec2f(.32+.36*r,.42+.16*fract(17.*r));
    let stem=q.x+q.y*(r-.5)*.54;
    let fork=max(0.,q.y+.18);
    let blade=min(abs(stem-.31*fork),abs(stem+.23*fork)+.012);
    let aa=.004+.29*texel;
    let leaf=(1.-smoothstep(-aa,aa,blade-.059+.06*q.y))
        *(1.-smoothstep(.12,.37,abs(q.y)));
    let tuft_density=smoothstep(.33,.61,.56*tone+.44*r);
    return tuft_density*(leaf*.48-.17)*(1.-smoothstep(.13,.72,texel));
}

// A sunlit facet and a dark foot, without geometry or neighbour samples.
fn stone_flakes(st:vec2f,texel:f32)->f32 {
    if texel>=1.25 {return 0.;}
    let uv=st*vec2f(.42,.58);
    let seed=noise(uv);
    let q=fract(uv)-(vec2f(.29)+.42*fract(vec2f(13.,31.)*seed));
    let edge=max(max(abs(q.x),abs(q.y)),.68*(abs(q.x)+abs(q.y)));
    let rim=.073+.147*seed;
    let aa=.01+.23*texel;
    let silhouette=1.-smoothstep(rim-aa,rim+aa,edge);
    let light=smoothstep(-aa,aa,q.y-.32*q.x+.025);
    return silhouette*(light-.44)*smoothstep(.12,.52,seed)*(1.-smoothstep(.27,1.25,texel));
}

fn terrain_finish(base:vec3f,key:u32,p:vec3f,pixel:f32)->vec3f {
    let texel=pixel/max(.34,cam.angles.z);
    let st=vec2f(.8*p.x+.6*p.z,.8*p.z-.6*p.x)+(p.y-65.)*vec2f(.37,.79);
    if key==13u && p.y<=59.01 && all(p.xz>=vec2f(3600.)) && all(p.xz<vec2f(3800.,4500.)){
        let eddy=mottling(p.xz/vec2f(6.,17.));
        let wave=sin(p.z*2.7+p.x*.33+eddy*9.)*.5+.5;
        return mix(vec3f(.087,.231,.249),vec3f(.288,.451,.426),eddy)
            +vec3f(.14,.16,.16)*smoothstep(.88,1.,wave)*(1.-smoothstep(.4,1.6,texel));
    }
    let broad=mottling(st/87.);
    let fine=1.-smoothstep(.14,.75,texel);
    let grain=(noise(st*2.)-.5)*fine;
    // Fixture main roads have a 47-cell surface and a gravel shoulder.
    // Side streets remain unmarked. Keep the terrain independent of hidden units.
    if key>=34u && cam.cut_max.w>0. {
        let radial=abs(length(p.xz-vec2f(4021.,4019.))-545.);
        let wear=.038*mottling(p.xz/45.)+.022*grain;
        let band=1.-smoothstep(129.,142.,radial);
        return vec3f(.20,.205,.212)+wear+.045*band;
    }
    if key>=34u {
        var road=worn_asphalt(base,st,broad,grain,texel);
        let lane=abs(fract((p.xz-.5)/1600.)*1600.-800.);
        let d=min(lane.x,lane.y);
        let along=max(lane.x,lane.y);
        if d<23.5 && along>23.5 {
            let aa=clamp(.52*texel,.075,2.);
            let drift=(broad-.5)*2.3;
            let wheel=stripe(abs(d-11.5+drift)-5.6,1.4,.85+aa);
            let rubber=1.-smoothstep(1.,8.,texel);
            let shoulder=smoothstep(17.,24.,d+drift+grain);
            road=mix(road*(1.-.18*wheel*rubber),TRACK_DUST,.53*shoulder);
            let junction=min(abs(along-232.),abs(along-496.));
            let district=all(lane<vec2f(512.)) && ((u32(p.x/1600.)+u32(p.z/1600.))%2u==0u);
            let edge_gap=select(1.,smoothstep(10.,12.,junction),district);
            let dash=stripe(d,.48,aa)*stripe((fract(along/48.)-.5)*48.,10.,aa);
            let paint=max(dash*smoothstep(32.,34.,along),stripe(d-20.5,.45,aa)*edge_gap);
            let chips=smoothstep(.2,.54,broad+.45*grain+.13);
            road=mix(road,vec3f(.78,.74,.63),paint*(.23+.5*chips)*(1.-smoothstep(.8,3.,texel)));
        }
        return road;
    }
    // ~35 m drainage patches cross many individual material cells.
    let basin=mottling(p.xz/281.+vec2f(9.3,3.1));
    let local_tone=mottling(p.xz/16.+vec2f(7.*broad,.09*p.y));
    let field=.4*broad+.33*local_tone+.27*basin;
    if key>=24u && key<=31u {
        let dry=smoothstep(.32,.69,field);
        let meadow=mix(FIELD_GREEN,FIELD_DRY,dry);
        let wet=mix(vec3f(.154,.227,.139),meadow,smoothstep(.14,.47,field));
        let tufts=field_cover(st,local_tone,texel);
        let bare=smoothstep(.63,.82,local_tone+.11*grain)*dry;
        let field_color=mix(mix(base,wet,.82),vec3f(.395,.324,.236),.88*bare);
        let detail=tufts*(1.-bare)+.42*bare*stone_flakes(st,texel);
        return field_color*(.81+.3*local_tone+.21*grain+detail);
    }
    let mineral=mix(base,vec3f(dot(base,vec3f(.21,.72,.07))),.26);
    if key>=14u && key<=17u {
        let chips=stone_flakes(st,texel);
        return mix(mineral,vec3f(.402,.367,.318),.44)*(.73+.48*field+.71*chips+.28*grain);
    }
    if key>=2u && key<=9u {
        let clay=mix(vec3f(.27,.211,.168),vec3f(.54,.457,.339),smoothstep(.22,.77,field));
        let chips=stone_flakes(st,texel)*smoothstep(.3,.69,local_tone);
        return mix(mineral,clay,.64)*(.85+.25*local_tone+.23*grain+.55*chips);
    }
    return mineral*(.81+.34*field+.29*grain);
}

// Surface treatment uses the actual hit face only. Do not fetch neighbours
// through an unseen room or treat cosmetic glazing as a sight opening.
fn masonry(base:vec3f,key:u32,p:vec3f,n:vec3f,pixel:f32)->vec3f {
    let wall=abs(n.y)<.5;
    let st=select(p.xz,vec2f(select(p.x,p.z,abs(n.x)>.5),p.y),wall);
    let fine=1.-smoothstep(.20,.85,pixel);
    let medium=1.-smoothstep(.70,2.2,pixel);
    let aa=max(.025,.52*pixel);
    let grain=(noise(st*3.)-.5)*fine;
    let rain=mottling(st/vec2f(3.2,22.));
    let wash=smoothstep(.48,.85,rain);
    let age=.97-.135*wash+.12*grain;

    if key<=51u {
        // Cast lintels, dressed stone bands and expansion joints on slabs.
        let pitch=select(vec2f(12.,12.),vec2f(6.,2.),wall);
        let tile=st/pitch;
        let edge=abs(fract(tile+.5)-.5)*pitch;
        let joint=stripe(min(edge.x,edge.y),.043,aa)*medium;
        let lime=mix(base,LIMESTONE,select(.28,.12,key>=46u));
        let flecks=step(.93,noise(st*5.))*fine;
        return lime*age*(1.-.2*joint-.105*flecks+.074*(noise(tile)-.5)*medium);
    }
    if key<=59u {
        // 250 x 81 mm coursing, recessed lime joints and a chipped upper arris.
        let row=floor(st.y/.65);
        let tile=vec2f((st.x+fract(row*.5)*2.)*.5,st.y/.65);
        let edge=abs(fract(tile+.5)-.5)*vec2f(2.,.65);
        let variation=noise(tile)-.5;
        let mortar=stripe(min(edge.x,edge.y),.036+.024*grain,aa);
        let lip=stripe(fract(tile.y)*.65-.086,.031,aa);
        let fired=mix(vec3f(.465,.272,.205),vec3f(.62,.359,.237),variation+.5);
        // Vary the clay batch slowly across the district. Keep courses
        // continuous across corners and retain a darker rain-washed face.
        let kiln=mottling(p.xz/96.);
        let clay=mix(base,mix(vec3f(.39,.268,.214),vec3f(.57,.331,.217),kiln),.71);
        let runoff=mix(vec3f(1.),vec3f(.76,.79,.77),wash*medium);
        let brick=mix(clay,fired,.41*fine)*age*runoff*(1.-.14*lip*fine);
        return mix(brick,vec3f(.64,.578,.482)*age,.70*mortar*fine);
    }
    if key<=73u {
        // Door leaves follow vertical boards. Cutaway floors reveal offset
        // end joints and nail heads without adding collision to the room.
        let board=floor(st.x);
        let run=st.y+floor(noise(vec2f(board,62.))*16.);
        let along=select(run,st.y,wall);
        let plank=vec2f(board,select(floor(run/20.),0.,wall));
        let edge=abs(fract(st.x+.5)-.5);
        let butt=select(abs(fract(run/20.+.5)-.5)*20.,20.,wall);
        let joint=stripe(min(edge,butt),.035,aa);
        let fibres=noise(vec2f(9.*st.x+.33*rain,along*.16));
        let nail=1.-smoothstep(.035,.058+aa,length(vec2f(edge-.19,butt-.28)));
        let timber=mix(base,vec3f(.415,.298,.213),.45)*age;
        return timber*(1.+.19*(noise(plank)-.5)*medium+(.20*(fibres-.5)-.32*joint-.51*nail)*fine);
    }
    if key<=75u {
        // A softly broken sky reflection and putty bars on the fixed transoms.
        let yaw=select(cam.angles.x,cam.angles.y,abs(n.x)>.5);
        let glaze=st.y+.34*st.x*yaw+cam.angles.z*4.;
        let sky=smoothstep(.22,.78,fract(glaze/16.))*(1.-smoothstep(.78,1.,fract(glaze/16.)));
        let reflectance=1.-abs(dot(cam.angles.xy,n.xz))*cam.angles.w;
        let glass=mix(vec3f(.115,.158,.162),vec3f(.457,.547,.579),
            .11+.28*reflectance+.24*mix(.5,sky,medium)+.17*rain+select(0.,.17,key==75u));
        // Steel casements. A shallow highlight along the putty and grime
        // at each lower edge share the same world-space pane coordinates.
        let pitch=vec2f(2.5,3.);
        let pane=st/pitch;
        let edge=abs(fract(pane+.5)-.5)*pitch;
        let rail=min(edge.x,edge.y);
        let bar=stripe(rail,.082,aa)*medium;
        let glint=stripe(rail-.14,.037,aa)*fine;
        let grime=(1.-smoothstep(.0,.22,fract(pane.y)))*medium;
        let tint=noise(floor(pane)+vec2f(17.,31.));
        let panel=glass*(1.+(tint-.5)*.40*medium-.22*grime)+vec3f(.081,.084,.079)*glint;
        return mix(panel,vec3f(.078,.085,.082),bar*.94);
    }
    if key>=80u && key<=87u {
        // Existing raised seams carry exposed metal; runoff stains the pans.
        if key<82u {return base*age;}
        let patina=mottling(p.xz/13.);
        let copper=mix(vec3f(.233,.264,.26),vec3f(.27,.396,.365),patina);
        let oxide=mix(base,copper,.67)*age;
        let ridge=select(1.,1.14,key>=84u);
        let fold=select(1.,.79,wall);
        let pitting=step(.955,noise(st*1.8))*fine;
        return mix(oxide*ridge*fold,vec3f(.39,.286,.176),.31*pitting);
    }
    return base;
}

fn vehicle_finish(base:vec3f,key:u32,p:vec3f,n:vec3f,pixel:f32,travel:f32)->vec3f {
    // Continuous coordinates in the articulated rest frame. Wear stays fixed
    // to the same armour plate as the hull and turret turn independently.
    let aa=max(.022,.5*pixel);
    let fine=1.-smoothstep(.23,.94,pixel);
    let st=select(select(p.xy,p.zy,abs(n.x)>.5),p.xz,abs(n.y)>.5);
    let wear=noise(st*4.);
    let dust=(1.-smoothstep(1.,11.,p.y))*(.19+.19*wear);
    let oil=vec3f(.096,.107,.102);
    let flange=vec3f(.455,.439,.371);
    // Wheel silhouettes stay inside the existing track envelope.
    if abs(n.x)>.5 && (p.x<1.1 || p.x>26.9) && p.y<7. && p.y>1. && p.z<56. {
        let hub_z=clamp(round((p.z-4.5)/7.),0.,7.)*7.+4.5;
        let wheel=vec2f(p.z-hub_z,p.y-4.);
        let angle=travel/2.4;
        let uv=mat2x2f(cos(angle),sin(angle),-sin(angle),cos(angle))*wheel;
        let r=length(uv);
        let disc=hub_colour(uv,vec3f(.243,.267,.197),aa);
        var band=mix(oil,disc,stripe(r,2.36,aa));
        band+=flange*stripe(r-2.4,.1,aa)*.47;
        band+=vec3f(.078)*stripe(r-3.05,.11,aa);
        // Perforated discs and drive sprocket teeth on the final axle.
        if fine>0. && r>1.4 {
            let a=atan2(uv.y,uv.x);
            let holes=fract(a*1.90986)-.5;
            band*=1.-.71*fine*stripe(holes,.19,aa)*stripe(r-1.87,.27,aa);
            if hub_z>50. {
                band=mix(band,flange,.64*fine*stripe(r-2.8,.37,aa)*stripe(fract(a*2.54648)-.5,.24,aa));
            }
        }
        return mix(band,TRACK_DUST,dust);
    }
    if key>=120u && key<=127u {
        let seam=abs(fract((p.z+select(travel,-travel,p.y>4.))*.5)-.5)*2.;
        let tread=mix(oil,flange,.18+.32*stripe(seam,.12,aa));
        let edge=min(p.x,28.-p.x);
        let joint=stripe(seam,.32,aa)*stripe(edge-.58,.49,aa);
        let pad=stripe(edge-2.5,1.24,aa)*stripe(seam-.61,.29,aa);
        let link=mix(tread,flange,.66*joint*fine)*(1.-.49*pad*fine);
        return mix(link*(.93+.14*wear),TRACK_DUST,dust);
    }
    if key>=128u && key<=131u {
        // Recessed cooling fins and exhaust soot.
        let fin=stripe(fract(p.x*.67)-.5,.11,aa)*fine;
        return mix(oil,TRACK_DUST,select(.11,.38,key==131u)+.21*fin);
    }
    if key<88u || key>119u {return base;}
    let camo=mottling((p.xz+p.y*vec2f(.29,.77))/7.);
    let paint=mix(vec3f(.16,.195,.13),vec3f(.39,.355,.26),smoothstep(.415,.52,camo));
    var steel=mix(base,paint,.58);
    if abs(n.x)>.5 && (p.x<1.1 || p.x>26.9) && p.y<10. {
        let shoe=fract((p.z-3.)/7.)*7.;
        let rim=stripe(shoe-3.,2.78,aa);
        steel*=.52+.48*rim;
        let nut=length(vec2f(abs(shoe-3.)-2.13,p.y-8.78));
        steel=mix(steel,flange,stripe(nut,.18,aa)*fine);
    }
    if fine>0. && abs(n.x)>.5 && p.y>14. && p.y<19. && min(p.x,28.-p.x)<3.2 {
        let tile=fract((p.z-21.)/6.)*6.-2.5;
        let panel=max(abs(tile)-2.18,abs(p.y-16.5)-1.89);
        steel*=1.-.55*stripe(panel,.105,aa)*fine;
        let bolt=length(abs(vec2f(tile,p.y-16.5))-vec2f(1.7,1.47));
        steel=mix(steel,flange,stripe(bolt,.2,aa)*fine);
    }
    if n.y>.5 && p.y>=20.9 {
        let radius=min(distance(p.xz,vec2f(9.5,26.5)),distance(p.xz,vec2f(18.5,32.5)));
        steel*=1.-.46*stripe(radius-2.73,.12,aa);
        steel*=1.+.22*stripe(radius-2.5,.1,aa)*fine;
    }
    if n.y>.5 && p.y>9. && p.y<13.1 && p.z>44. {
        // Glacis welds and paired towing cables.
        let x=abs(p.x-14.);
        steel*=1.-.41*stripe(p.z-45.,.15,aa)*fine;
        let rope=abs(x-7.8+.28*(p.z-44.));
        steel=mix(steel,oil,stripe(rope,.36,aa)*fine);
        steel=mix(steel,flange,stripe(rope,.17,aa)*fine*(.57+.22*sin(p.z*12.)));
    }
    if p.y>14. && p.z>50. {
        // Cannon collar and blackened muzzle.
        steel*=1.-.32*stripe(p.z-62.,.3,aa)-.4*smoothstep(74.,80.,p.z);
    }
    let streak=mottling(st*vec2f(.78,.115));
    steel*=.9+.17*streak+.105*fine*(wear-.5);
    let chip=smoothstep(.949,1.,wear)*max(n.y,0.)*fine;
    return mix(mix(steel,TRACK_DUST,dust),flange,chip*.6);
}
