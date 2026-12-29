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
    recordings::init();
    // Yoto returns to a fixed callback. Resolve its original view before
    // starting the station poller or loading the rest of the music shell.
    if router::folio() {
        dom::show("appRail", false);
        router::init();
        return;
    }
    lyrics::init();
    library::init();
    downloads::init();
    reader::init();
    radio::init();
    router::init();
    services::init();
}
