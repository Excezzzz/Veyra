use super::*;
#[cfg(unix)]
use std::io::Seek;
use std::io::{Cursor, Read};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
#[cfg(unix)]
use std::process::Stdio;

pub type View = (Value, Option<Arc<gpui::Image>>);

pub fn preview(s: &Session, e: &Entry, page: u32, enabled: bool) -> Result<View> {
    let mut magic = [0; 512];
    s.prefix(e, &mut magic).map_err(|e| e.to_string())?;
    let pdf = magic.starts_with(b"%PDF-");
    let svg = e.name.to_ascii_lowercase().ends_with(".svg")
        || String::from_utf8_lossy(&magic)
            .trim_start_matches('\u{feff}')
            .trim_start()
            .starts_with("<svg");
    let archive = archive_kind(&magic);
    if !pdf && !svg && archive.is_none() && image::guess_format(&magic).is_err() {
        let v = s.preview(e, page).map_err(|_| "Просмотр недоступен")?;
        let mut view = serde_json::json!(v);
        if v.kind == "Текст" {
            // Include overlap so assignments split across two pages stay protected.
            let start = (page as u64 * 16384).saturating_sub(512);
            let chunk = s.window(e, start, 17408).map_err(|_| "Read error")?;
            view["sensitive"] = desktop::sensitive_text(&String::from_utf8_lossy(&chunk)).into();
        }
        return Ok((view, None));
    }
    if !enabled || e.bytes > 32 * 1024 * 1024 {
        return Err("Медиапросмотр отключён или файл больше 32 МиБ".into());
    }
    let mut bytes = Vec::new();
    s.reader(e)
        .and_then(|mut r| r.read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    if let Some(format) = archive {
        #[cfg(windows)]
        let listing = crate::browse::archive(&e.name, &bytes)
            .ok()
            .flatten()
            .ok_or("Unsupported or damaged archive")?
            .into_bytes();
        #[cfg(unix)]
        let listing=run_isolated(&bytes,&["/usr/bin/bsdtar","-tf","-"],2<<20)
        .map_err(|_|"Не удалось прочитать архив. Нужны bubblewrap и bsdtar. Возможны шифрование, повреждение или слишком большой список файлов.")?;
        let text = String::from_utf8_lossy(&listing);
        let count = text.lines().count();
        return Ok((
            serde_json::json!({"kind":format!("{format} · {count}"),"text":text,"pages":1}),
            None,
        ));
    }
    let (png, pages, kind) = if svg {
        #[cfg(windows)]
        let raster = crate::native::png(
            crate::documents::svg(std::str::from_utf8(&bytes).map_err(|_| "SVG")?)
                .map_err(|_| "Invalid SVG")?,
        )?;
        #[cfg(unix)]
        let raster = run_isolated(
            &bytes,
            &[
                "/usr/bin/rsvg-convert",
                "--keep-aspect-ratio",
                "--width",
                "1600",
                "--height",
                "1600",
            ],
            16 << 20,
        )
        .map_err(|_| "SVG недоступен. Проверьте файл, bubblewrap и rsvg-convert.")?;
        (photo(&raster).map_err(|_| "SVG")?.0, 1, "SVG".to_owned())
    } else if pdf {
        #[cfg(windows)]
        let (png, pages) =
            crate::documents::render_page(bytes.clone(), page).map_err(|_| "Invalid PDF")?;
        #[cfg(unix)]
        let (png, pages) = pdf_page(&bytes, page).map_err(
            |_| "PDF недоступен. Проверьте документ, bubblewrap и poppler (pdfinfo, pdftoppm).",
        )?;
        (png, pages, "PDF".to_owned())
    } else {
        let (png, kind) = photo(&bytes)
            .map_err(|_| "Изображение повреждено, слишком велико или формат не поддерживается")?;
        (png, 1, kind)
    };
    let (width, height) =
        image::ImageReader::with_format(Cursor::new(&png), image::ImageFormat::Png)
            .into_dimensions()
            .map_err(|_| "PNG")?;
    Ok((
        serde_json::json!({"kind":kind,"pages":pages,"width":width,"height":height,"sensitive":svg && desktop::sensitive_text(&String::from_utf8_lossy(&bytes))}),
        Some(Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Png,
            png,
        ))),
    ))
}
fn photo(input: &[u8]) -> image::ImageResult<(Vec<u8>, String)> {
    use image::ImageDecoder;
    let mut r = image::ImageReader::new(Cursor::new(input)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(12000);
    limits.max_image_height = Some(12000);
    limits.max_alloc = Some(160 << 20);
    r.limits(limits);
    let mut decoder = r.into_decoder()?;
    if decoder.total_bytes() > 128 << 20 {
        return Err(std::io::Error::other("image limit").into());
    }
    let orientation = decoder.orientation()?;
    let mut img = image::DynamicImage::from_decoder(decoder)?;
    img.apply_orientation(orientation);
    let size = format!("{} × {}", img.width(), img.height());
    if img.width().max(img.height()) > 2048 {
        img = img.thumbnail(2048, 2048);
    }
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png)?;
    Ok((out.into_inner(), size))
}

// Anonymous tmpfs files keep the document off disk. Only the toolchain and fonts
// are mounted in the renderer's private namespace. Never fall back to a host process.
#[cfg(unix)]
fn run_isolated(bytes: &[u8], args: &[&str], limit: u64) -> std::io::Result<Vec<u8>> {
    use std::io::{Error, Write};
    let mut src = tempfile::tempfile_in("/dev/shm")?;
    src.write_all(bytes)?;

    src.rewind()?;
    let mut out = tempfile::tempfile_in("/dev/shm")?;
    let mut c = Command::new("/usr/bin/timeout");
    c.env_clear()
        .env("PATH", "/usr/bin")
        .env("LC_ALL", "C.UTF-8")
        .args([
            "-k",
            "1",
            "12",
            "/usr/bin/bwrap",
            "--unshare-all",
            "--die-with-parent",
            "--new-session",
            "--ro-bind",
            "/usr",
            "/usr",
            "--ro-bind",
            "/lib",
            "/lib",
            "--ro-bind-try",
            "/lib64",
            "/lib64",
            "--ro-bind-try",
            "/etc/fonts",
            "/etc/fonts",
            "--dev",
            "/dev",
            "--chdir",
            "/",
            "--",
        ])
        .args(args)
        .stdin(src.try_clone()?)
        .stdout(out.try_clone()?)
        .stderr(Stdio::null());
    unsafe {
        c.pre_exec(move || {
            for (resource, max) in [
                (libc::RLIMIT_AS, 512 << 20),
                (libc::RLIMIT_CPU, 8),
                (libc::RLIMIT_FSIZE, limit),
            ] {
                if libc::setrlimit(
                    resource,
                    &libc::rlimit {
                        rlim_cur: max,
                        rlim_max: max,
                    },
                ) != 0
                {
                    return Err(Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    if !c.status()?.success() {
        return Err(Error::other("media reader"));
    }
    out.rewind()?;
    let mut data = Vec::new();
    out.read_to_end(&mut data)?;
    Ok(data)
}
#[cfg(unix)]
fn pdf_page(bytes: &[u8], page: u32) -> std::io::Result<(Vec<u8>, u32)> {
    use std::io::Error;
    let run = |args: &[&str], limit| run_isolated(bytes, args, limit);
    let info = run(&["/usr/bin/pdfinfo", "-"], 65536)?;
    let pages = String::from_utf8_lossy(&info)
        .lines()
        .rev()
        .find_map(|s| s.strip_prefix("Pages:")?.trim().parse::<u32>().ok())
        .filter(|n| page < *n && *n <= 100000)
        .ok_or(Error::other("page"))?;
    let n = (page + 1).to_string();
    let png = run(
        &[
            "/usr/bin/pdftoppm",
            "-f",
            &n,
            "-l",
            &n,
            "-singlefile",
            "-scale-to",
            "1800",
            "-png",
            "-",
        ],
        16 << 20,
    )?;
    Ok((photo(&png).map_err(Error::other)?.0, pages))
}


fn archive_kind(header: &[u8]) -> Option<&'static str> {
    if header.get(257..262) == Some(b"ustar") {
        return Some("TAR");
    }
    let formats: &[(&[u8], &str)] = &[
        (b"PK\x03\x04", "ZIP"),
        (b"PK\x05\x06", "ZIP"),
        (b"7z\xbc\xaf\x27\x1c", "7z"),
        (b"Rar!\x1a\x07", "RAR"),
        (b"\x1f\x8b", "gzip"),
        (b"\xfd7zXZ\0", "XZ"),
        (b"BZh", "bzip2"),
        (b"\x28\xb5\x2f\xfd", "Zstandard"),
        (b"!<arch>\n", "ar"),
        (b"070701", "cpio"),
        (b"MSCF", "CAB"),
    ];
    formats
        .iter()
        .find_map(|(sig, format)| header.starts_with(sig).then_some(*format))
}
