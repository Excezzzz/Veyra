use crate::locale::tr;
use anyhow::{Result, ensure};
use resvg::{tiny_skia, usvg};

pub fn svg(source: &str) -> Result<image::RgbaImage> {
    ensure!(
        source.len() <= 2 << 20,
        tr("SVG exceeds 2 MiB", "Размер SVG превышает 2 МиБ")
    );
    let xml = roxmltree::Document::parse_with_options(
        source,
        roxmltree::ParsingOptions {
            nodes_limit: 20_000,
            ..Default::default()
        },
    )?;
    ensure!(
        xml.root_element().tag_name().name() == "svg",
        tr("Invalid SVG", "Некорректный SVG")
    );
    let mut has_text = false;
    for node in xml.descendants().filter(|n| n.is_element()) {
        // Keep resource expansion and intermediate render surfaces bounded.
        ensure!(
            node.ancestors().take(65).count() <= 64,
            tr("SVG too deep", "Слишком большая глубина вложенности SVG")
        );
        let tag = node.tag_name().name();
        has_text |= tag == "text";
        ensure!(
            !matches!(
                tag,
                "script"
                    | "image"
                    | "foreignObject"
                    | "filter"
                    | "pattern"
                    | "marker"
                    | "use"
                    | "mask"
            ) && node
                .attributes()
                .all(|a| a.name() != "href" || a.value().starts_with('#')),
            tr("Unsupported SVG resource", "Неподдерживаемый ресурс SVG")
        );
    }
    // usvg's default resolver can open absolute paths even without resources_dir.
    let mut options = usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    if has_text {
        options.fontdb_mut().load_system_fonts();
    }
    let tree = usvg::Tree::from_xmltree(&xml, &options)?;
    let size = tree.size();
    let longest = size.width().max(size.height());
    ensure!(
        (0.01..=1_000_000.).contains(&longest),
        tr("Invalid SVG size", "Некорректный размер SVG")
    );
    let scale = (2048. / longest).min(1.);
    let width = (size.width() * scale).round().max(1.) as u32;
    let height = (size.height() * scale).round().max(1.) as u32;
    let mut pixmap = tiny_skia::Pixmap::new(width, height)
        .ok_or_else(|| anyhow::anyhow!(tr("Invalid SVG size", "Некорректный размер SVG")))?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    let mut rgba = image::RgbaImage::new(width, height);
    for (out, pixel) in rgba.pixels_mut().zip(pixmap.pixels()) {
        let c = pixel.demultiply();
        *out = image::Rgba([c.red(), c.green(), c.blue(), c.alpha()]);
    }
    Ok(rgba)
}

#[cfg(windows)]
pub use pdf::{Pdf, render_page};

#[cfg(windows)]
mod pdf {
    use crate::locale::tr;
    use anyhow::{Result, ensure};
    use eframe::egui::{self, ColorImage, TextureHandle};
    use std::sync::mpsc::{self, Receiver, Sender};
    use windows::{
        Data::Pdf::{PdfDocument, PdfPageRenderOptions},
        Storage::Streams::{
            Buffer, DataReader, DataWriter, InMemoryRandomAccessStream, InputStreamOptions,
        },
        Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    };

    enum Reply {
        Opened(usize),
        Page(usize, Option<ColorImage>),
    }

    pub struct Pdf {
        requests: Sender<usize>,
        replies: Receiver<Reply>,
        count: usize,
        pending: bool,
        pages: Vec<(usize, Option<TextureHandle>)>,
    }

    pub fn render_page(bytes: Vec<u8>, page: u32) -> Result<(Vec<u8>, u32)> {
        let pdf = Pdf::new(bytes)?;
        let wait = std::time::Duration::from_secs(30);
        let Reply::Opened(count) = pdf.replies.recv_timeout(wait)? else {
            anyhow::bail!("PDF")
        };
        ensure!((page as usize) < count);
        pdf.requests.send(page as usize)?;
        let Reply::Page(_, Some(img)) = pdf.replies.recv_timeout(wait)? else {
            anyhow::bail!("PDF")
        };
        let rgba = image::RgbaImage::from_fn(img.size[0] as u32, img.size[1] as u32, |x, y| {
            image::Rgba(img[(x as usize, y as usize)].to_srgba_unmultiplied())
        });
        Ok((
            crate::native::png(rgba).map_err(anyhow::Error::msg)?,
            count as u32,
        ))
    }
    impl Pdf {

        pub fn new(bytes: Vec<u8>) -> Result<Self> {
            let (requests, rx) = mpsc::channel();
            let (tx, replies) = mpsc::channel();
            std::thread::Builder::new()
                .name("PDF preview".into())
                .spawn(move || {
                    // All WinRT objects are created and dropped on this worker.
                    unsafe {
                        if RoInitialize(RO_INIT_MULTITHREADED).is_ok() {
                            let _ = serve(bytes, rx, tx);
                            RoUninitialize();
                        }
                    }
                })?;
            Ok(Self {
                requests,
                replies,
                count: 0,
                pending: true,
                pages: Vec::new(),
            })
        }

        pub fn show(&mut self, ui: &mut egui::Ui) {
            let mut scroll = egui::ScrollArea::vertical().id_salt("pdf");
            match self.replies.try_recv() {
                Ok(Reply::Opened(count)) => {
                    self.count = count;
                    scroll = scroll.vertical_scroll_offset(0.);
                    self.pending = false;
                }
                Ok(Reply::Page(index, image)) => {
                    self.pending = false;
                    let texture =
                        image.map(|img| ui.ctx().load_texture("PDF page", img, Default::default()));
                    self.pages.push((index, texture));
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    ui.label(tr(
                        "PDF preview unavailable. Check the document and Windows PDF support.",
                        "Просмотр PDF недоступен. Проверьте документ и поддержку PDF в Windows.",
                    ));
                    return;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
            if self.count == 0 {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(40));
                ui.spinner();
                return;
            }
            let width = (ui.available_width() - 16.).clamp(1., 1200.);
            let height = (width * 1.35).max(400.);
            scroll.show_rows(ui, height, self.count, |ui, rows| {
                self.pages.retain(|(index, _)| rows.contains(index));
                for index in rows {
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
                    let area = rect.shrink2(egui::vec2(0., 22.));
                    let mut label = format!("{} / {}", index + 1, self.count);
                    match self.pages.iter().find(|(i, _)| *i == index) {
                        Some((_, Some(texture))) => {
                            let size = texture.size_vec2();
                            let scale = (area.width() / size.x).min(area.height() / size.y);
                            egui::Image::new(texture).paint_at(
                                ui,
                                egui::Rect::from_center_size(area.center(), size * scale),
                            );
                        }
                        Some((_, None)) => {
                            label.push_str(tr(" · Page unavailable", " · Страница недоступна"))
                        }
                        None => {
                            if !self.pending {
                                self.pending = self.requests.send(index).is_ok();
                            }
                            label.push_str(tr(" · Loading…", " · Загрузка…"));
                        }
                    }
                    ui.painter().text(
                        rect.center_top(),
                        egui::Align2::CENTER_TOP,
                        label,
                        egui::FontId::default(),
                        ui.visuals().text_color(),
                    );
                }
            });
            if self.pending {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(40));
            }
        }
    }

    fn serve(bytes: Vec<u8>, requests: Receiver<usize>, replies: Sender<Reply>) -> Result<()> {
        let input = InMemoryRandomAccessStream::new()?;
        let writer = DataWriter::new()?;
        writer.WriteBytes(&bytes)?;
        let written = input.WriteAsync(&writer.DetachBuffer()?)?.join()?;
        ensure!(
            written as usize == bytes.len(),
            tr("Incomplete PDF", "PDF записан не полностью")
        );
        drop(bytes);
        input.Seek(0)?;
        let document = PdfDocument::LoadFromStreamAsync(&input)?.join()?;
        let count = document.PageCount()? as usize;
        ensure!(
            (1..=10_000).contains(&count),
            tr("Invalid PDF page count", "Некорректное число страниц PDF")
        );
        if replies.send(Reply::Opened(count)).is_ok() {
            for index in requests {
                let image = render(&document, index as u32).ok();
                if replies.send(Reply::Page(index, image)).is_err() {
                    break;
                }
            }
        }
        Ok(())
    }

    fn render(document: &PdfDocument, index: u32) -> Result<ColorImage> {
        let page = document.GetPage(index)?;
        let size = page.Size()?;
        ensure!(
            size.Width.is_finite()
                && size.Height.is_finite()
                && size.Width > 0.
                && size.Height > 0.,
            tr("Invalid PDF page", "Некорректная страница PDF")
        );
        let longest = size.Width.max(size.Height);
        let options = PdfPageRenderOptions::new()?;
        options.SetDestinationWidth((size.Width / longest * 2048.).round().max(1.) as u32)?;
        options.SetDestinationHeight((size.Height / longest * 2048.).round().max(1.) as u32)?;
        let output = InMemoryRandomAccessStream::new()?;
        let result = page
            .RenderWithOptionsToStreamAsync(&output, &options)?
            .join();
        page.Close()?;
        result?;
        let len = u32::try_from(output.Size()?)?;
        ensure!(
            (1..=20 << 20).contains(&len),
            tr(
                "Invalid PDF raster size",
                "Некорректный размер растрового изображения PDF"
            )
        );
        output.Seek(0)?;
        let buffer = output
            .ReadAsync(&Buffer::Create(len)?, len, InputStreamOptions::None)?
            .join()?;
        let mut bytes = vec![0; len as usize];
        DataReader::FromBuffer(&buffer)?.ReadBytes(&mut bytes)?;
        let mut reader =
            image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(2048);
        limits.max_image_height = Some(2048);
        limits.max_alloc = Some(32 << 20);
        reader.limits(limits);
        let image = reader.decode()?.into_rgba8();
        Ok(ColorImage::from_rgba_unmultiplied(
            [image.width() as usize, image.height() as usize],
            image.as_raw(),
        ))
    }
}
