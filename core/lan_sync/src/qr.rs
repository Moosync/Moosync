use qrcode::{EcLevel, QrCode, types::Color};

use crate::error::LanSyncError;

/// A rendered QR code as an RGBA image (black modules on white, with the
/// standard 4 module quiet zone so phone cameras pick it up reliably).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

const QUIET_ZONE: usize = 4;

#[tracing::instrument(level = "debug", skip_all)]
pub fn render(text: &str, scale: usize) -> Result<QrImage, LanSyncError> {
    let code = QrCode::with_error_correction_level(text.as_bytes(), EcLevel::M)
        .map_err(|err| LanSyncError::Qr(err.to_string()))?;
    let modules = code.width();
    let colors = code.to_colors();
    let scale = scale.max(1);
    let side = (modules + QUIET_ZONE * 2) * scale;
    let mut rgba = vec![255u8; side * side * 4];

    for (index, color) in colors.iter().enumerate() {
        if *color == Color::Dark {
            paint_module(&mut rgba, side, scale, index % modules, index / modules);
        }
    }

    Ok(QrImage {
        width: side as u32,
        height: side as u32,
        rgba,
    })
}

#[tracing::instrument(level = "trace", skip_all)]
fn paint_module(rgba: &mut [u8], side: usize, scale: usize, column: usize, row: usize) {
    let x0 = (column + QUIET_ZONE) * scale;
    let y0 = (row + QUIET_ZONE) * scale;
    for y in y0..y0 + scale {
        for x in x0..x0 + scale {
            let offset = (y * side + x) * 4;
            rgba[offset] = 0;
            rgba[offset + 1] = 0;
            rgba[offset + 2] = 0;
        }
    }
}
