//! Read-only, path-free raster worker for the Windows PDF++ preview handler.
//! All requests and responses use little-endian u32 fields over private pipes.

use std::io::{self, Read, Write};
use std::process::ExitCode;
use std::sync::Arc;

use pdfcraft_render::{OpenError, PageInfo, PageRenderer, RenderConfig, RenderRequest, inspect};

const MAX_INPUT: usize = 128 * 1024 * 1024;
const MAX_PAGES: usize = 10_000;
const MAX_SIDE: f32 = 4096.0;
const MAX_PIXELS: f32 = 8_000_000.0;
const OK: u32 = 0;
const PASSWORD: u32 = 1;
const INVALID: u32 = 2;
const LIMIT: u32 = 3;
const PARTIAL: u32 = 4;

fn read_u32(input: &mut impl Read) -> io::Result<u32> {
    let mut bytes = [0; 4];
    input.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

fn put_u32(output: &mut impl Write, value: u32) -> io::Result<()> {
    output.write_all(&value.to_le_bytes())
}

fn status(output: &mut impl Write, value: u32) -> io::Result<()> {
    put_u32(output, value)?;
    output.flush()
}

fn serve(input: &mut impl Read, output: &mut impl Write) -> io::Result<()> {
    let mut version = [0; 4];
    input.read_exact(&mut version)?;
    if &version != b"PVP1" {
        return status(output, INVALID);
    }
    let length = read_u32(input)? as usize;
    if length == 0 || length > MAX_INPUT {
        return status(output, LIMIT);
    }
    let mut bytes = vec![0; length];
    input.read_exact(&mut bytes)?;
    let bytes = Arc::new(bytes);
    // Use inspection and rasterization only. Never open through Session, which supports
    // document actions/scripts; never execute links, write files or resolve attachment paths.
    let info = match inspect(bytes.clone(), None) {
        Ok(info) => info,
        Err(OpenError::NeedsPassword | OpenError::WrongPassword) => return status(output, PASSWORD),
        Err(_) => return status(output, INVALID),
    };
    if info.pages.is_empty() || info.pages.len() > MAX_PAGES {
        return status(output, LIMIT);
    }
    let mut renderer = PageRenderer::new(bytes, RenderConfig::default().on_screen());
    if renderer.page_count() != info.pages.len() {
        return status(output, INVALID);
    }
    put_u32(output, OK)?;
    put_u32(output, info.pages.len() as u32)?;
    for page in &info.pages {
        put_u32(output, page.width.to_bits())?;
        put_u32(output, page.height.to_bits())?;
    }
    output.flush()?;

    loop {
        let page = match read_u32(input) {
            Ok(page) => page as usize,
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(e) => return Err(e),
        };
        let width = read_u32(input)? as f32;
        let Some(geometry) = info.pages.get(page) else {
            status(output, INVALID)?;
            continue;
        };
        if !(1.0..=MAX_SIDE).contains(&width) {
            status(output, LIMIT)?;
            continue;
        }
        send_raster(&mut renderer, output, page, width, geometry)?;
    }
}

fn send_raster(renderer: &mut PageRenderer, output: &mut impl Write, page: usize, width: f32, geometry: &PageInfo) -> io::Result<()> {
    let w = geometry.width;
    let h = geometry.height;
    // Floor the pixel allowance slightly to leave room for rounding both dimensions.
    let scale = (width / w).min(MAX_SIDE / h).min(((MAX_PIXELS - 8192.0) / (w * h)).sqrt());
    if !scale.is_finite() || scale <= 0.0 {
        return status(output, LIMIT);
    }
    let frame = renderer.render(RenderRequest { page, scale, ..RenderRequest::default() });
    let pixels = u64::from(frame.width) * u64::from(frame.height);
    if frame.error.is_some()
        || pixels == 0
        || pixels > MAX_PIXELS as u64
        || frame.width > MAX_SIDE as u32
        || frame.height > MAX_SIDE as u32
        || frame.rgba.len() as u64 != pixels * 4
    {
        return status(output, INVALID);
    }
    // GDI's 32-bit premultiplied bitmap expects BGRA, not the renderer's RGBA.
    let mut bgra = Vec::with_capacity(frame.rgba.len());
    for rgba in frame.rgba.chunks_exact(4) {
        bgra.extend_from_slice(&[rgba[2], rgba[1], rgba[0], rgba[3]]);
    }
    put_u32(output, if frame.warnings.is_empty() { OK } else { PARTIAL })?;
    put_u32(output, frame.width)?;
    put_u32(output, frame.height)?;
    output.write_all(&bgra)?;
    output.flush()
}

fn main() -> ExitCode {
    let input = io::stdin();
    let output = io::stdout();
    match serve(&mut input.lock(), &mut io::BufWriter::new(output.lock())) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Original minimal PDF generated in the test: black rectangle, two differently sized pages.
    fn pdf() -> Vec<u8> {
        let mut bytes = b"%PDF-1.4\n".to_vec();
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 200] /Resources << >> /Contents 5 0 R >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << >> /Contents 5 0 R >>",
            "<< /Length 15 >>\nstream\n0 0 50 50 re f\nendstream",
        ];
        let mut offsets = Vec::new();
        for (index, object) in objects.iter().enumerate() {
            offsets.push(bytes.len());
            bytes.extend_from_slice(format!("{} 0 obj\n{}\nendobj\n", index + 1, object).as_bytes());
        }
        let xref = bytes.len();
        bytes.extend_from_slice(b"xref\n0 6\n0000000000 65535 f \n");
        for offset in offsets {
            bytes.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        bytes.extend_from_slice(format!("trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes());
        bytes
    }

    #[test]
    fn one_stream_can_preview_different_pages() -> io::Result<()> {
        let pdf = pdf();
        let mut input = b"PVP1".to_vec();
        put_u32(&mut input, pdf.len() as u32)?;
        input.extend(pdf);
        for page in [0, 1] {
            put_u32(&mut input, page)?;
            put_u32(&mut input, 100)?;
        }
        let mut response = Vec::new();
        serve(&mut input.as_slice(), &mut response)?;
        let mut response = response.as_slice();
        assert_eq!(read_u32(&mut response)?, OK);
        assert_eq!(read_u32(&mut response)?, 2);
        let mut geometry = [0; 16];
        response.read_exact(&mut geometry)?;
        for page in [0, 1] {
            let code = read_u32(&mut response)?;
            assert!(code == OK || code == PARTIAL);
            let w = read_u32(&mut response)?;
            let h = read_u32(&mut response)?;
            assert_eq!(h > w, page == 0);
            let mut pixels = vec![0; (w * h * 4) as usize];
            response.read_exact(&mut pixels)?;
            assert!(pixels.chunks_exact(4).any(|p| p[0] < 100 && p[3] == 255));
        }
        assert!(response.is_empty());
        Ok(())
    }

    #[test]
    fn oversized_length_is_rejected_before_reading_payload() -> io::Result<()> {
        let mut input = b"PVP1".to_vec();
        put_u32(&mut input, MAX_INPUT as u32 + 1)?;
        let mut response = Vec::new();
        serve(&mut input.as_slice(), &mut response)?;
        assert_eq!(response, LIMIT.to_le_bytes());
        Ok(())
    }
}
