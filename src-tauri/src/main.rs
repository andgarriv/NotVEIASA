// Sin consola en las versiones release de Windows. ¡No quitar!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    itv_watcher_lib::run()
}
