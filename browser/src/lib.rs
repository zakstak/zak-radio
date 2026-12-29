mod api;
mod covers;
mod dom;
mod downloads;
mod icons;
mod library;
mod lyrics;
mod native;
mod player;
mod radio;
mod reader;
mod recordings;
mod router;
mod services;

#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn start() {
    dom::init();
    player::init();
    lyrics::init();
    library::init();
    downloads::init();
    reader::init();
    recordings::init();
    radio::init();
    router::init();
    services::init();
}
