mod api;
mod covers;
mod dom;
mod icons;
mod library;
mod lyrics;
mod native;
mod player;
mod radio;
mod reader;
mod router;
mod services;

#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn start() {
    dom::init();
    player::init();
    lyrics::init();
    library::init();
    reader::init();
    radio::init();
    router::init();
    services::init();
}
