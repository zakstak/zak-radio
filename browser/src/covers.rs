//! Bound image fetches before assigning src, leaving room for audio requests.
//! The observer defers offscreen thumbnails until they're near the viewport.
pub mod sleeve;

use crate::dom::*;
use futures::{
    StreamExt,
    channel::mpsc::{UnboundedSender, unbounded},
};
use gloo_timers::future::TimeoutFuture;
use wasm_bindgen::{JsCast, closure::Closure};
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{
    CanvasRenderingContext2d, Element, HtmlCanvasElement, HtmlImageElement, IntersectionObserver,
    IntersectionObserverEntry, IntersectionObserverInit,
};

struct Job {
    image: HtmlImageElement,
    src: String,
    attempts: u32,
}

thread_local! {
    static QUEUE: UnboundedSender<Job> = {
        let (tx, rx) = unbounded();
        spawn_local(rx.for_each_concurrent(3, download));
        tx
    };
    static OBSERVER: Option<IntersectionObserver> = {
        let callback = Closure::<dyn Fn(js_sys::Array, IntersectionObserver)>::new(|entries: js_sys::Array, observer: IntersectionObserver| {
            for entry in entries.iter() {
                let entry = entry.unchecked_into::<IntersectionObserverEntry>();
                let image = entry.target();
                if !image.is_connected() {
                    observer.unobserve(&image);
                } else if entry.is_intersecting() {
                    observer.unobserve(&image);
                    if let Some(src) = image.get_attribute("data-lazy-cover") {
                        let _ = image.remove_attribute("data-lazy-cover");
                        load(&image, &src);
                    }
                }
            }
        });
        let options = IntersectionObserverInit::new();
        options.set_root_margin("160px");
        let observer = IntersectionObserver::new_with_options(callback.as_ref().unchecked_ref(), &options).ok();
        if observer.is_some() {
            callback.forget();
        }
        observer
    };
}

pub fn lazy(image: &Element, src: &str) {
    OBSERVER.with(|observer| {
        if let Some(observer) = observer {
            attribute(image, "data-lazy-cover", src);
            observer.observe(image);
        } else {
            load(image, src);
        }
    });
}

pub fn load(image: &Element, src: &str) {
    if image.get_attribute("data-cover-url").as_deref() == Some(src) {
        return;
    }
    if image.id() == "cover" {
        class(image, "is-decoded", false);
    }
    attribute(image, "data-cover-url", src);
    enqueue(Job {
        image: image.clone().unchecked_into(),
        src: src.to_owned(),
        attempts: 0,
    });
}

fn enqueue(job: Job) {
    QUEUE.with(|queue| {
        let _ = queue.unbounded_send(job);
    });
}
async fn download(mut job: Job) {
    let image = &job.image;
    let current = || {
        image.is_connected() && image.get_attribute("data-cover-url").as_deref() == Some(&job.src)
    };
    if !current() {
        return;
    }
    image.set_src(&job.src);
    let loaded = JsFuture::from(image.decode()).await.is_ok() || image.natural_width() > 0;
    if !current() {
        return;
    }
    if !loaded && job.attempts < 2 {
        job.attempts += 1;
        spawn_local(async move {
            TimeoutFuture::new(700 * job.attempts).await;
            enqueue(job);
        });
    } else if image.id() == "cover" {
        if loaded {
            class(image, "is-decoded", true);
            crate::native::artwork(job.src, image);
            style(
                &document().document_element().unwrap(),
                "--art-tint",
                &tint(image).unwrap_or_default(),
            );
        } else {
            crate::radio::fallback();
        }
    } else if !loaded && let Some(tile) = image.parent_element() {
        sleeve::paint(&tile, &image.get_attribute("data-art").unwrap_or_default());
    }
}

pub fn clear_stage() {
    let image = id("cover");
    let _ = image.remove_attribute("data-cover-url");
    let _ = image.remove_attribute("src");
    style(&document().document_element().unwrap(), "--art-tint", "");
}

// Favor higher-chroma pixels so grey borders don't wash out the stage tint.
fn tint(image: &HtmlImageElement) -> Option<String> {
    let canvas: HtmlCanvasElement = el("canvas", "", "").unchecked_into();
    canvas.set_width(12);
    canvas.set_height(12);
    let ctx: CanvasRenderingContext2d = canvas.get_context("2d").ok()??.unchecked_into();
    ctx.draw_image_with_html_image_element_and_dw_and_dh(image, 0., 0., 12., 12.)
        .ok()?;
    let pixels = ctx.get_image_data(0., 0., 12., 12.).ok()?.data();
    let mut rgb = [0u32; 3];
    let mut sum = 0;
    for pixel in pixels.as_chunks::<4>().0 {
        let channels = &pixel[..3];
        let weight = 32 + u32::from(channels.iter().max()? - channels.iter().min()?);
        sum += weight;
        for (total, color) in rgb.iter_mut().zip(channels) {
            *total += u32::from(*color) * weight;
        }
    }
    let [r, g, b] = rgb.map(|n| (n + sum / 2) / sum);
    Some(format!("rgb({r} {g} {b})"))
}

pub fn squares(image: &HtmlImageElement) -> Option<serde_json::Value> {
    let w = f64::from(image.natural_width());
    let h = f64::from(image.natural_height());
    let side = w.min(h);
    let canvas: HtmlCanvasElement = el("canvas", "", "").unchecked_into();
    let ctx: CanvasRenderingContext2d = canvas.get_context("2d").ok()??.unchecked_into();
    let mut images = Vec::new();
    for size in [96, 256, 512] {
        canvas.set_width(size);
        canvas.set_height(size);
        ctx.draw_image_with_html_image_element_and_sw_and_sh_and_dx_and_dy_and_dw_and_dh(
            image,
            (w - side) / 2.,
            (h - side) / 2.,
            side,
            side,
            0.,
            0.,
            size.into(),
            size.into(),
        )
        .ok()?;
        let url = canvas
            .to_data_url_with_type_and_encoder_options("image/jpeg", &0.86.into())
            .ok()?;
        images.push(
            serde_json::json!({"src":url,"sizes":format!("{size}x{size}"),"type":"image/jpeg"}),
        );
    }
    Some(serde_json::Value::Array(images))
}
