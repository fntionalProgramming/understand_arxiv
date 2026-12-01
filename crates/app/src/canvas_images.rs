//! Images on the canvas: choosing or dropping a file, copying it into the project, and loading
//! it again. Only [`store::check_image`] decides what can be decoded, not a file's name.

use std::{collections::HashMap, sync::Arc};

use gpui::{
    AnyElement, Context, Div, Image, ImageFormat, ObjectFit, Pixels, RenderImage, Role,
    SharedString, SvgRenderer, Task, Window, div, img, prelude::*, px,
};
use project::{Content, Object, Point, Rect};
use store::{ImageError, ImageKind, Store, check_image};

use crate::{paper_view::PaperView, theme::Theme, tokio_bridge};

/// The longest side of an image when it's added, at 100 %. Smaller images aren't enlarged.
const LONGEST: f32 = 400.;
/// How far apart images are that were dropped together.
const APART: f32 = 24.;
const BROKEN: &str = "This image can't be shown";

/// A file to add. Its name and place aren't kept.
pub enum Source {
    #[cfg(not(target_family = "wasm"))]
    File(std::path::PathBuf),
    /// From the page, or a test.
    #[cfg_attr(not(target_family = "wasm"), allow(dead_code))]
    Bytes(Vec<u8>),
}

#[derive(Debug, thiserror::Error)]
enum AddError {
    #[error(transparent)]
    Refused(#[from] ImageError),
    #[cfg(not(target_family = "wasm"))]
    #[error("Couldn't read the image: {0}")]
    Read(#[from] std::io::Error),
    #[error("This image is damaged")]
    Damaged,
    #[error(transparent)]
    Store(#[from] store::StoreError),
}

#[derive(Clone)]
enum Loaded {
    Loading,
    Ready(Arc<Image>),
    Broken,
}

/// The project's images.
#[derive(Default)]
pub struct Gallery {
    /// Where they are, and the project's id.
    store: Option<(Arc<Store>, String)>,
    /// Those that were near the view, by number.
    loaded: HashMap<u64, Loaded>,
    /// Why the latest image couldn't be added.
    pub error: Option<SharedString>,
}

#[cfg(test)]
impl Gallery {
    pub fn is_loaded(&self, number: u64) -> bool {
        let loaded = self.loaded.get(&number);
        loaded.is_some_and(|image| !matches!(image, Loaded::Loading))
    }

    pub fn image(&self, number: u64) -> Option<Arc<Image>> {
        match self.loaded.get(&number)? {
            Loaded::Ready(image) => Some(image.clone()),
            _ => None,
        }
    }
}

impl Source {
    /// Everything in it, but not much more than is allowed.
    fn read(self) -> Result<Vec<u8>, AddError> {
        match self {
            #[cfg(not(target_family = "wasm"))]
            Self::File(path) => {
                use std::io::Read;
                // Opening a pipe, for example, could wait forever.
                if !std::fs::metadata(&path)?.is_file() {
                    return Err(ImageError::Kind.into());
                }
                let mut bytes = Vec::new();
                let file = std::fs::File::open(path)?;
                file.take(store::MOST_BYTES as u64 + 1)
                    .read_to_end(&mut bytes)?;
                Ok(bytes)
            }
            Self::Bytes(bytes) => Ok(bytes),
        }
    }
}

/// Wraps an image's bytes for gpui, if they're safe to decode.
fn wrap(bytes: Vec<u8>) -> Result<Arc<Image>, ImageError> {
    let format = match check_image(&bytes)? {
        ImageKind::Png => ImageFormat::Png,
        ImageKind::Jpeg => ImageFormat::Jpeg,
        ImageKind::Gif => ImageFormat::Gif,
        ImageKind::Webp => ImageFormat::Webp,
    };
    Ok(Arc::new(Image::from_bytes(format, bytes)))
}

/// Reads an image and decodes it, which shows whether it's damaged, and how big it is once a
/// photo is turned the right way up. Call it off the UI thread.
fn decode(
    source: Source,
    renderer: SvgRenderer,
) -> Result<(Arc<Image>, Arc<RenderImage>), AddError> {
    let image = wrap(source.read()?)?;
    let decoded = image.to_image_data(renderer);
    let decoded = decoded.map_err(|_| AddError::Damaged)?;
    Ok((image, decoded))
}

impl PaperView {
    /// Where the project's images are.
    pub fn with_images(mut self, store: Arc<Store>, project: String) -> Self {
        self.board.gallery.store = Some((store, project));
        self
    }

    /// Asks for an image file, which then goes in the middle of the view.
    pub fn choose_image(&mut self, cx: &mut Context<Self>) {
        self.board.tool = None;
        self.board.gallery.error = None;
        cx.notify();
        #[cfg(target_family = "wasm")]
        crate::web_shell::choose_image();
        #[cfg(not(target_family = "wasm"))]
        {
            let chosen = cx.prompt_for_paths(gpui::PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Add image".into()),
            });
            cx.spawn(async move |this, cx| {
                let chosen = chosen.await;
                this.update(cx, |this, cx| match chosen {
                    Ok(Ok(Some(paths))) => {
                        let files = paths.into_iter().map(Source::File);
                        this.add_images(files.collect(), None, cx).detach();
                    }
                    Ok(Err(e)) => this.image_failed(format!("Couldn't choose a file: {e}"), cx),
                    Ok(Ok(None)) | Err(_) => {}
                })
                .ok();
            })
            .detach();
        }
    }

    /// Goes over the whole canvas, so that no item hides it from a drop. It takes no clicks. In
    /// the browser, the page gets the dropped files.
    pub fn drop_area(cx: &Context<Self>) -> Div {
        let area = div().absolute().inset_0();
        #[cfg(not(target_family = "wasm"))]
        let area = area.on_drop(
            cx.listener(|this, files: &gpui::ExternalPaths, window, cx| {
                let files = files.paths().iter().cloned().map(Source::File);
                this.add_images(files.collect(), Some(window.mouse_position()), cx)
                    .detach();
            }),
        );
        #[cfg(target_family = "wasm")]
        let _ = cx;
        area
    }

    /// Copies images into the project, one after another, and places them where they were
    /// dropped, or else in the middle of the view.
    pub fn add_images(
        &mut self,
        sources: Vec<Source>,
        at: Option<gpui::Point<Pixels>>,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        if !self.board.is_ready() {
            return Task::ready(());
        }
        self.board.gallery.error = None;
        let at = match at {
            Some(at) => self.board.to_doc(at),
            None => self.board.center(),
        };
        let store = self.board.gallery.store.clone();
        cx.spawn(async move |this, cx| {
            let Some((store, project)) = store else {
                return;
            };
            for (i, source) in sources.into_iter().enumerate() {
                let renderer = cx.update(|cx| cx.svg_renderer());
                let decoded = cx.background_spawn(async move { decode(source, renderer) });
                let added = match decoded.await {
                    Ok((image, decoded)) => {
                        let (store, project, copy) =
                            (store.clone(), project.clone(), image.clone());
                        let number = tokio_bridge::spawn(async move {
                            store.add_image(&project, copy.bytes()).await
                        });
                        let number = number.await.map_err(AddError::from);
                        number.map(|number| (number, image, decoded))
                    }
                    Err(e) => Err(e),
                };
                let x = at.x + APART * i as f32;
                let y = at.y + APART * i as f32;
                let shown = this.update(cx, |this, cx| match added {
                    Ok((number, image, decoded)) => {
                        this.image_added(number, image, &decoded, Point { x, y }, cx);
                    }
                    Err(e) => this.image_failed(e.to_string(), cx),
                });
                if shown.is_err() {
                    return; // The project is closed.
                }
            }
        })
    }

    fn image_added(
        &mut self,
        number: u64,
        image: Arc<Image>,
        decoded: &RenderImage,
        at: Point,
        cx: &mut Context<Self>,
    ) {
        let size = decoded.size(0);
        let (width, height) = (size.width.0 as f32, size.height.0 as f32);
        let scale = (LONGEST / width.max(height).max(1.)).min(1.);
        let (width, height) = (width * scale, height * scale);
        let bounds = Rect {
            x: at.x - width / 2.,
            y: at.y - height / 2.,
            width,
            height,
        };
        let ready = Loaded::Ready(image);
        self.board.gallery.loaded.insert(number, ready);
        self.add_item(Content::Image(number), bounds, cx);
    }

    fn image_failed(&mut self, reason: String, cx: &mut Context<Self>) {
        self.board.gallery.error = Some(reason.into());
        cx.notify();
    }

    /// Starts loading the images near the view that aren't loaded yet.
    pub fn load_images(&mut self, shown: &[Object], cx: &mut Context<Self>) {
        for object in shown {
            let Object::Item(id) = object else { continue };
            let item = self.doc.read(cx).item(*id);
            let Some(Content::Image(number)) = item.map(|item| &item.content) else {
                continue;
            };
            let (number, gallery) = (*number, &mut self.board.gallery);
            if gallery.loaded.contains_key(&number) {
                continue;
            }
            let Some((store, project)) = gallery.store.clone() else {
                continue;
            };
            gallery.loaded.insert(number, Loaded::Loading);
            let read = tokio_bridge::spawn(async move { store.read_image(&project, number).await });
            cx.spawn(async move |this, cx| {
                let image = match read.await {
                    Ok(Some(bytes)) => cx.background_spawn(async move { wrap(bytes).ok() }).await,
                    _ => None,
                };
                let image = image.map_or(Loaded::Broken, Loaded::Ready);
                this.update(cx, |this, cx| {
                    this.board.gallery.loaded.insert(number, image);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    /// Frees the images, because the project closes. gpui would keep them until the app quits.
    pub fn free_images(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (_, image) in self.board.gallery.loaded.drain() {
            let Loaded::Ready(image) = image else {
                continue;
            };
            if let Some(decoded) = image.clone().get_render_image(window, cx) {
                cx.drop_image(decoded, Some(window));
            }
            image.remove_asset(cx);
        }
    }

    /// Draws an image in its item's box, or `status.error` if it can't be shown.
    pub fn draw_image(&self, number: u64, theme: Theme) -> AnyElement {
        match self.board.gallery.loaded.get(&number) {
            Some(Loaded::Ready(image)) => img(image.clone())
                .size_full()
                .object_fit(ObjectFit::Contain)
                .with_fallback(move || broken(theme))
                .into_any_element(),
            Some(Loaded::Broken) => broken(theme),
            Some(Loaded::Loading) | None => div().size_full().bg(theme.divider).into_any_element(),
        }
    }
}

fn broken(theme: Theme) -> AnyElement {
    div()
        .id("broken-image")
        .debug_selector(|| "broken-image".into())
        .role(Role::Alert)
        .aria_label(BROKEN)
        .size_full()
        .p_2()
        .overflow_hidden()
        .border_1()
        .border_color(theme.error)
        .bg(theme.surface)
        .text_color(theme.error)
        .text_size(px(13.))
        .child(BROKEN)
        .into_any_element()
}
