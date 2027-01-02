//! Runs without the app. Type commands such as {"do":"look","on":true}, and it prints what happens.

use link::{Link, Options};

fn main() {
    let mut args = std::env::args().skip(1);
    let settings = args.next().expect("usage: console <settings file> <folder for received files> [name]");
    let downloads = args.next().expect("a folder for received files");
    let mut options = Options::new(settings.into(), downloads.clone().into(), std::path::Path::new(&downloads).join("pictures"));
    options.name = args.next();
    let link = Link::new(options, |event| println!("{}", serde_json::to_string(&event).unwrap())).unwrap();
    for line in std::io::stdin().lines() {
        match serde_json::from_str(&line.unwrap()) {
            Ok(command) => link.obey(command),
            Err(e) => eprintln!("{e}"),
        }
    }
}
