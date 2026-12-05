//! The app icon, if there is one: `assets/icon.png`, a square picture. It is built into the
//! program for the window and the loading screen, and into the `.exe` for Explorer.

use std::env;
use std::error::Error;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};

/// The size the program keeps the icon at.
const SIZE: u32 = 256;
/// The sizes in the `.exe`'s icon, made from the picture so that Windows needn't scale it.
const ICO_SIZES: [u32; 5] = [16, 32, 48, 64, 256];

/// RGBA, row by row, `size` square.
struct Picture {
    size: u32,
    rgba: Vec<u8>,
}

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo::rustc-check-cfg=cfg(has_icon)");
    println!("cargo::rerun-if-changed=build.rs");
    // The folder, not the file: naming a missing file would rebuild every time.
    println!("cargo::rerun-if-changed=../../assets");
    let source = Path::new("../../assets/icon.png");
    if !source.is_file() {
        return Ok(());
    }
    let picture = read_png(source)?;
    let out = PathBuf::from(env::var("OUT_DIR")?);
    std::fs::write(out.join("icon.rgba"), resize(&picture, SIZE).rgba)?;
    if env::var("CARGO_CFG_TARGET_OS")? == "windows" {
        let ico = out.join("icon.ico");
        std::fs::write(&ico, ico_file(&picture)?)?;
        let ico = ico.to_str().ok_or("the build folder's path isn't UTF-8")?;
        winresource::WindowsResource::new()
            .set_icon(ico)
            .compile()?;
    }
    println!("cargo::rustc-cfg=has_icon");
    Ok(())
}

fn read_png(path: &Path) -> Result<Picture, Box<dyn Error>> {
    let mut decoder = png::Decoder::new(BufReader::new(File::open(path)?));
    // Eight bits a channel, with alpha.
    decoder.set_transformations(
        png::Transformations::normalize_to_color8() | png::Transformations::ALPHA,
    );
    let mut reader = decoder.read_info()?;
    let bytes = reader
        .output_buffer_size()
        .ok_or("assets/icon.png is too big")?;
    let mut data = vec![0; bytes];
    let info = reader.next_frame(&mut data)?;
    if info.width != info.height {
        return Err("assets/icon.png must be square".into());
    }
    data.truncate(info.buffer_size());
    let rgba = match info.color_type {
        png::ColorType::Rgba => data,
        png::ColorType::GrayscaleAlpha => data
            .chunks_exact(2)
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        other => return Err(format!("assets/icon.png: unexpected colour type {other:?}").into()),
    };
    Ok(Picture {
        size: info.width,
        rgba,
    })
}

/// Each pixel the average of the area it covers, weighted by alpha. Scaling up by a whole factor
/// keeps pixel art sharp.
fn resize(from: &Picture, size: u32) -> Picture {
    let scale = f64::from(from.size) / f64::from(size);
    // The source pixels a pixel covers along one axis, and how much of each.
    let span = |at: u32| {
        let (start, end) = (f64::from(at) * scale, f64::from(at + 1) * scale);
        (start as u32..(end.ceil() as u32).min(from.size))
            .map(move |i| (i, end.min(f64::from(i + 1)) - start.max(f64::from(i))))
    };
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (mut sum, mut alpha, mut area) = ([0.0; 3], 0.0, 0.0);
            for (row, high) in span(y) {
                for (column, wide) in span(x) {
                    let at = ((row * from.size + column) * 4) as usize;
                    let weight = wide * high;
                    let a = f64::from(from.rgba[at + 3]) * weight;
                    for (channel, sum) in sum.iter_mut().enumerate() {
                        *sum += f64::from(from.rgba[at + channel]) * a;
                    }
                    alpha += a;
                    area += weight;
                }
            }
            for sum in sum {
                let color = if alpha > 0.0 { sum / alpha } else { 0.0 };
                rgba.push(color.round() as u8);
            }
            rgba.push((alpha / area).round() as u8);
        }
    }
    Picture { size, rgba }
}

/// An `.ico` file holding the picture at [`ICO_SIZES`], each as a PNG.
fn ico_file(picture: &Picture) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut images = Vec::new();
    for size in ICO_SIZES {
        let scaled = resize(picture, size);
        let mut data = Vec::new();
        let mut encoder = png::Encoder::new(&mut data, size, size);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header()?.write_image_data(&scaled.rgba)?;
        images.push((size, data));
    }
    // The header, then a directory entry per image, then the images.
    let mut file = vec![0, 0, 1, 0];
    file.extend((images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len();
    for (size, data) in &images {
        // 256 is written as 0.
        let side = (*size % 256) as u8;
        file.extend([side, side, 0, 0]);
        file.extend(1u16.to_le_bytes());
        file.extend(32u16.to_le_bytes());
        file.extend((data.len() as u32).to_le_bytes());
        file.extend((offset as u32).to_le_bytes());
        offset += data.len();
    }
    for (_, data) in images {
        file.extend(data);
    }
    Ok(file)
}
