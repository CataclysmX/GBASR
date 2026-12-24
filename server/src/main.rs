use std::net::TcpListener;

fn main() {
    // Only this computer unless told otherwise
    let at = std::env::args().nth(1).unwrap_or(format!("127.0.0.1:{}", gbasr_server::PORT));
    let l = TcpListener::bind(&at).unwrap_or_else(|e| { eprintln!("{at} : {e}"); std::process::exit(1) });
    println!("Page des joueurs : http://{at}/");
    gbasr_server::serve(l)
}
