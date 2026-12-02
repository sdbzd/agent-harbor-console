//! Embed standard Win32 icon resources without another build dependency.
//! MSVC link.exe accepts the binary .res format. GNU uses windres to convert.
#[path = "src/desktop/icon.rs"]
mod icon;
use std::io::Write;
use icon::{pixels,Variant};
fn u16le(out:&mut Vec<u8>,v:u16){out.extend_from_slice(&v.to_le_bytes());}
fn u32le(out:&mut Vec<u8>,v:u32){out.extend_from_slice(&v.to_le_bytes());}
fn align(out:&mut Vec<u8>){while out.len()%4!=0{out.push(0);}}
fn resource(out:&mut Vec<u8>,kind:u16,id:u16,data:&[u8]){
    align(out);u32le(out,data.len() as u32);u32le(out,32);
    u16le(out,0xffff);u16le(out,kind);u16le(out,0xffff);u16le(out,id);
    u32le(out,0);u16le(out,if kind==0{0}else{0x1030});u16le(out,0);u32le(out,0);u32le(out,0);
    out.extend_from_slice(data);align(out);
}
fn dib(size:usize,variant:Variant)->Vec<u8>{
    let rgba=pixels(size,variant);let stride=(size+31)/32*4;let mut out=Vec::new();
    u32le(&mut out,40);u32le(&mut out,size as u32);u32le(&mut out,(size*2) as u32);
    u16le(&mut out,1);u16le(&mut out,32);u32le(&mut out,0);u32le(&mut out,0);
    for _ in 0..4{u32le(&mut out,0);}
    for y in (0..size).rev(){for x in 0..size{
        let p=&rgba[(y*size+x)*4..][..4];out.extend_from_slice(&[p[2],p[1],p[0],p[3]]);
    }}
    for y in (0..size).rev(){let mut mask=vec![0u8;stride];for x in 0..size{
        if rgba[(y*size+x)*4+3]==0{mask[x/8]|=0x80>>(x%8);}
    }out.extend_from_slice(&mask);}
    out
}
fn main(){
    println!("cargo:rerun-if-changed=src/desktop/icon.rs");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref()!=Ok("windows"){return;}
    let mut res=Vec::new();resource(&mut res,0,0,&[]);let mut next_id=201u16;
    for (group_id,variant) in [(101,Variant::Brand),(102,Variant::Ready),(103,Variant::Warning),(104,Variant::Offline)]{
        let sizes:&[usize]=if group_id==101{&[16,24,32,48,64,128,256]}else{&[16,24,32,48]};
        let mut group=Vec::new();u16le(&mut group,0);u16le(&mut group,1);u16le(&mut group,sizes.len() as u16);
        for &size in sizes{
            let image=dib(size,variant);resource(&mut res,3,next_id,&image);
            group.extend_from_slice(&[if size==256{0}else{size as u8},if size==256{0}else{size as u8},0,0]);
            u16le(&mut group,1);u16le(&mut group,32);u32le(&mut group,image.len() as u32);u16le(&mut group,next_id);next_id+=1;
        }
        resource(&mut res,14,group_id,&group);
    }
    let out=std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());let path=out.join("harbor-icons.res");
    std::fs::File::create(&path).unwrap().write_all(&res).unwrap();
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref()==Ok("msvc"){
        println!("cargo:rustc-link-arg-bin=fag-console={}",path.display());
    }else{
        let object=out.join("harbor-icons.o");let rc=std::env::var_os("WINDRES").unwrap_or_else(||"windres".into());
        let status=std::process::Command::new(rc).arg("-J").arg("res").arg("-O").arg("coff").arg("-i").arg(&path).arg("-o").arg(&object).status().expect("windres required for Windows GNU builds");
        assert!(status.success(),"windres failed");println!("cargo:rustc-link-arg-bin=fag-console={}",object.display());
    }
}
