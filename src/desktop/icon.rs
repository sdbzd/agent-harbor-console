//! Shared icon rasterizer, included by the app and build script.
//! Blue rounded square, white H, colored status dot at the lower-right.
#[derive(Clone, Copy)]
pub enum Variant { Brand, Ready, Warning, Offline }
pub fn pixels(size: usize, variant: Variant) -> Vec<u8> {
    let mut rgba = Vec::with_capacity(size * size * 4);
    for y in 0..size { for x in 0..size {
        let mut sum = [0u32; 4];
        for sy in 0..4 { for sx in 0..4 {
            let px = (x as f32 + (sx as f32 + 0.5)/4.0) / size as f32;
            let py = (y as f32 + (sy as f32 + 0.5)/4.0) / size as f32;
            let dx = (px-0.5).abs(); let dy = (py-0.5).abs();
            let edge = (dx-0.30).max(0.0).powi(2)+(dy-0.30).max(0.0).powi(2);
            let mut color = if edge <= 0.14f32.powi(2) {
                [(35.0+12.0*py) as u8,(110.0-38.0*py) as u8,(207.0-27.0*py) as u8,255]
            } else { [0,0,0,0] };
            let h = py >= 0.25 && py <= 0.73 &&
                ((px >= 0.26 && px <= 0.37) || (px >= 0.63 && px <= 0.74)
                 || (py >= 0.43 && py <= 0.55 && px >= 0.26 && px <= 0.74));
            if h && color[3] != 0 { color = [245,250,255,255]; }
            if !matches!(variant, Variant::Brand) {
                let dot = (px-0.79).powi(2)+(py-0.79).powi(2);
                if dot <= 0.18f32.powi(2) {
                    color = if dot > 0.135f32.powi(2) { [255,255,255,255] } else {
                        match variant { Variant::Ready => [23,170,92,255], Variant::Warning => [236,160,31,255],
                            Variant::Offline => [220,64,74,255], Variant::Brand => unreachable!() }
                    };
                }
            }
            for k in 0..3 { sum[k] += color[k] as u32 * color[3] as u32; }
            sum[3] += color[3] as u32;
        }}
        if sum[3] == 0 { rgba.extend_from_slice(&[0,0,0,0]); }
        else { rgba.extend_from_slice(&[(sum[0]/sum[3]) as u8,(sum[1]/sum[3]) as u8,(sum[2]/sum[3]) as u8,(sum[3]/16) as u8]); }
    }}
    rgba
}
