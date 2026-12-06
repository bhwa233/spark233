use image::{ImageBuffer, Rgba};
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Graphics::Gdi::{
        BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC,
        GetDIBits, GetObjectW, ReleaseDC,
    },
    UI::{
        Shell::{SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGetFileInfoW},
        WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO},
    },
};

/// Extracts the Windows Shell icon for `target` and caches it as a PNG under `data_dir/icon-cache`.
/// Returns `Ok(Some(png_path))` when an icon is available.
pub fn cached_icon_png(data_dir: &Path, target: &Path) -> io::Result<Option<PathBuf>> {
    if !target.exists() {
        return Ok(None);
    }
    let cache_dir = data_dir.join("icon-cache");
    fs::create_dir_all(&cache_dir)?;
    let key = cache_key(target);
    let png_path = cache_dir.join(format!("{key}.png"));
    if png_path.is_file() {
        return Ok(Some(png_path));
    }
    let Some(icon) = shell_icon(target) else {
        return Ok(None);
    };
    let extracted = hicon_to_rgba(icon);
    unsafe { DestroyIcon(icon) };
    let Some((width, height, rgba)) = extracted else {
        return Ok(None);
    };
    let Some(image) = ImageBuffer::<Rgba<u8>, _>::from_raw(width, height, rgba) else {
        return Ok(None);
    };
    let mut encoded = Vec::new();
    let mut cursor = io::Cursor::new(&mut encoded);
    image
        .write_to(&mut cursor, image::ImageFormat::Png)
        .map_err(io::Error::other)?;
    crate::storage::write_atomic(&png_path, &encoded)?;
    Ok(Some(png_path))
}

fn cache_key(path: &Path) -> String {
    let mut hasher = Sha256::new();
    hasher.update(path.to_string_lossy().to_ascii_lowercase().as_bytes());
    let digest = hasher.finalize();
    digest[..12].iter().map(|b| format!("{b:02x}")).collect()
}

fn shell_icon(path: &Path) -> Option<HICON> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut info = SHFILEINFOW::default();
    let ok = unsafe {
        SHGetFileInfoW(
            wide.as_ptr(),
            0,
            &mut info,
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        )
    };
    (ok != 0 && !info.hIcon.is_null()).then_some(info.hIcon)
}

fn hicon_to_rgba(icon: HICON) -> Option<(u32, u32, Vec<u8>)> {
    let mut info = ICONINFO::default();
    if unsafe { GetIconInfo(icon, &mut info) } == 0 {
        return None;
    }
    let result = (|| {
        let hbm = if !info.hbmColor.is_null() {
            info.hbmColor
        } else {
            info.hbmMask
        };
        if hbm.is_null() {
            return None;
        }
        let mut bmp = BITMAP::default();
        if unsafe {
            GetObjectW(
                hbm,
                size_of::<BITMAP>() as i32,
                (&mut bmp as *mut BITMAP).cast(),
            )
        } == 0
        {
            return None;
        }
        let width = u32::try_from(bmp.bmWidth).ok()?;
        let height = u32::try_from(bmp.bmHeight.abs()).ok()?;
        if width == 0 || height == 0 {
            return None;
        }
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                biHeight: -(height as i32), // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bgra = vec![0u8; (width as usize) * (height as usize) * 4];
        let dc = unsafe { GetDC(null_mut()) };
        if dc.is_null() {
            return None;
        }
        let rows = unsafe {
            GetDIBits(
                dc,
                hbm,
                0,
                height,
                bgra.as_mut_ptr().cast(),
                &mut bmi,
                DIB_RGB_COLORS,
            )
        };
        unsafe { ReleaseDC(null_mut(), dc) };
        if rows == 0 {
            return None;
        }
        let mut any_alpha = false;
        for px in bgra.as_chunks_mut::<4>().0 {
            px.swap(0, 2); // BGRA -> RGBA
            if px[3] != 0 {
                any_alpha = true;
            }
        }
        if !any_alpha {
            for px in bgra.as_chunks_mut::<4>().0 {
                px[3] = 255;
            }
        }
        Some((width, height, bgra))
    })();
    unsafe {
        if !info.hbmColor.is_null() {
            DeleteObject(info.hbmColor);
        }
        if !info.hbmMask.is_null() {
            DeleteObject(info.hbmMask);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_and_caches_windows_executable_icon_as_png() {
        let dir = tempfile::tempdir().unwrap();
        let comspec = PathBuf::from(std::env::var_os("ComSpec").unwrap());
        let icon = cached_icon_png(dir.path(), &comspec).unwrap().unwrap();
        assert!(icon.is_file());
        let img = image::open(&icon).unwrap();
        assert!(img.width() >= 16 && img.height() >= 16);
    }
}
