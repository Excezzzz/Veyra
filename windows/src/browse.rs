pub const LIVE_LIMIT: u64 = 32 << 20;
use crate::privacy;
use anyhow::{Result, ensure};
use std::io::Cursor;

pub(crate) fn archive(name: &str, bytes: &[u8]) -> Result<Option<String>> {
    use std::{fmt::Write, io::Read};
    let mut list = String::new();
    let mut append = |name: &str| -> Result<()> {
        ensure!(
            name.len() <= 4096 && list.len() + name.len() < 128 * 1024,
            crate::locale::tr(
                "Archive listing too large",
                "Слишком большой список файлов архива"
            )
        );
        writeln!(list, "{}", name.escape_debug())?;
        Ok(())
    };
    if bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06") {
        let zip = zip::ZipArchive::new(Cursor::new(bytes))?;
        ensure!(
            zip.len() <= 4096,
            crate::locale::tr("More than 4096 entries", "Более 4096 записей")
        );
        for entry in zip.file_names() {
            append(&entry?)?;
        }
    } else if bytes.get(257..262) == Some(b"ustar")
        || (bytes.starts_with(b"\x1f\x8b") && (name.ends_with(".tar.gz") || name.ends_with(".tgz")))
    {
        let input: Box<dyn Read + '_> = if bytes.starts_with(b"\x1f\x8b") {
            Box::new(flate2::read::GzDecoder::new(bytes))
        } else {
            Box::new(bytes)
        };
        let mut tar = tar::Archive::new(input.take(32 << 20));
        for (i, entry) in tar.entries()?.raw(true).enumerate() {
            ensure!(
                i < 4096,
                crate::locale::tr("More than 4096 entries", "Более 4096 записей")
            );
            let e = entry?;
            if !matches!(e.header().entry_type().as_byte(), b'x' | b'g' | b'L' | b'K') {
                append(&String::from_utf8_lossy(&e.path_bytes()))?;
            }
        }
    } else {
        return Ok(None);
    }
    Ok(Some(format!(
        "{}\n\n{list}",
        crate::locale::tr("Archive listing only", "Содержимое архива")
    )))
}
pub enum Content {
    Text(String),
    Image(image::RgbaImage),
    #[cfg(windows)]
    Pdf(crate::documents::Pdf),
    Unsupported,
}
pub struct Preview {
    pub name: String,
    pub masked: bool,
    pub content: Content,
}
impl Preview {
    pub fn new(name: String, bytes: Vec<u8>) -> Result<Self> {
        ensure!(
            bytes.len() as u64 <= crate::browse::LIVE_LIMIT,
            crate::locale::tr("Preview limit is 32 MiB", "Лимит просмотра 32 МиБ")
        );
        let mut masked = privacy::requires_reveal(&name);
        let content = if matches!(
            image::guess_format(&bytes),
            Ok(image::ImageFormat::Png | image::ImageFormat::Jpeg | image::ImageFormat::Bmp)
        ) {
            let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(8192);
            limits.max_image_height = Some(8192);
            limits.max_alloc = Some(64 << 20);
            reader.limits(limits);
            let image = reader.decode()?;
            ensure!(
                u64::from(image.width()) * u64::from(image.height()) <= 16_000_000,
                crate::locale::tr("Image too large", "Слишком большое изображение")
            );
            Content::Image(
                if image.width().max(image.height()) > 2048 {
                    image.thumbnail(2048, 2048)
                } else {
                    image
                }
                .to_rgba8(),
            )
        } else if let Some(list) = archive(&name, &bytes)? {
            Content::Text(list)
        } else if bytes.starts_with(b"%PDF-") {
            #[cfg(windows)]
            {
                Content::Pdf(crate::documents::Pdf::new(bytes)?)
            }
            #[cfg(not(windows))]
            {
                Content::Unsupported
            }
        } else if name.to_ascii_lowercase().ends_with(".svg")
            || String::from_utf8_lossy(&bytes[..bytes.len().min(512)])
                .trim_start_matches('\u{feff}')
                .trim_start()
                .starts_with("<svg")
        {
            let source = std::str::from_utf8(&bytes)?;
            masked |= privacy::sensitive_text(source);
            Content::Image(crate::documents::svg(source)?)
        } else if let Ok(mut text) = String::from_utf8(bytes)
            && !text
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        {
            if text.len() > 128 * 1024 {
                text.truncate(text.floor_char_boundary(128 * 1024));
                text.push_str("\n… Preview limited to 128 KiB");
            }
            masked |= privacy::sensitive_text(&text);
            Content::Text(text)
        } else {
            Content::Unsupported
        };
        Ok(Self {
            name,
            masked,
            content,
        })
    }
}
pub fn validate(path: &str) -> Result<()> {
    ensure!(
        path.starts_with('/')
            && path.len() <= 4096
            && !path.chars().any(char::is_control)
            && (path == "/"
                || !path[1..].split('/').any(|p| matches!(
                    p,
                    "" | "." | ".." | ".ssh" | ".gnupg" | "statusnik-backup"
                ))),
        crate::locale::tr(
            "Use an absolute path without restricted directories",
            "Введите абсолютный путь без защищённых каталогов"
        )
    );
    Ok(())
}
pub type Rows = Vec<(String, bool, u64)>;
// The remote command is constant. User input is read from stdin only.
pub const SCRIPT: &str = r#"exec /usr/bin/python3 -IS -c '
import sys,os,stat,json
p=sys.stdin.buffer.readline(4098).rstrip(b"\n")
flags=os.O_NOFOLLOW|os.O_NONBLOCK|os.O_RDONLY
fd=os.open(b"/",flags|os.O_DIRECTORY)
for part in p.split(b"/")[1:] if p!=b"/" else []:
    if part in (b"",b".",b"..",b".ssh",b".gnupg",b"statusnik-backup"):sys.exit(1)
    info=os.stat(part,dir_fd=fd,follow_symlinks=False)
    if not (stat.S_ISDIR(info.st_mode) or stat.S_ISREG(info.st_mode)):sys.exit(1)
    child=os.open(part,flags,dir_fd=fd)
    os.close(fd)
    fd=child
s=os.fstat(fd)
if stat.S_ISDIR(s.st_mode):
    rows=[]
    with os.scandir(fd) as entries:
        for e in entries:
            if e.name in (".ssh",".gnupg","statusnik-backup"): continue
            try:
                e.name.encode("utf8")
                st=e.stat(follow_symlinks=False)
            except (OSError,UnicodeError): continue
            if (stat.S_ISREG(st.st_mode) or stat.S_ISDIR(st.st_mode)) and e.name.isprintable():
                rows.append([e.name,stat.S_ISDIR(st.st_mode),st.st_size])
                if len(rows)>20000:sys.exit(42)
    data=b"D"+json.dumps(rows,ensure_ascii=False).encode()
elif stat.S_ISREG(s.st_mode) and s.st_nlink==1:
    if s.st_size>33554432:sys.exit(42)
    data=b"F"+os.read(fd,s.st_size+1)
    if len(data)!=s.st_size+1 or os.fstat(fd).st_ctime_ns!=s.st_ctime_ns:sys.exit(1)
else:sys.exit(1)
sys.stdout.buffer.write(b"VYR2"+len(data).to_bytes(4,"big")+data)
'"#;

pub enum View {
    Directory(String, Rows),
    File(Preview),
}
pub fn parse(path: String, bytes: &[u8]) -> Result<View> {
    ensure!(
        bytes.len() >= 9
            && bytes.starts_with(b"VYR2")
            && u32::from_be_bytes(bytes[4..8].try_into()?) as usize == bytes.len() - 8,
        crate::locale::tr("Incomplete SSH response", "Неполный ответ SSH")
    );
    match bytes[8] {
        b'D' => {
            let mut rows: Rows = serde_json::from_slice(&bytes[9..])?;
            ensure!(
                rows.len() <= 20000,
                crate::locale::tr("Too many entries", "Слишком много записей")
            );
            for (name, _, _) in &rows {
                ensure!(
                    !name.contains('/') && !name.is_empty(),
                    crate::locale::tr("Invalid filename", "Некорректное имя файла")
                );
                validate(&format!("/{name}"))?;
            }
            rows.sort_unstable_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            Ok(View::Directory(path, rows))
        }
        b'F' => Ok(View::File(Preview::new(path, bytes[9..].to_vec())?)),
        _ => anyhow::bail!(crate::locale::tr(
            "Unknown SSH response",
            "Неизвестный ответ SSH"
        )),
    }
}
