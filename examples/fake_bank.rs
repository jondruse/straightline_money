//! Runs Straightline next to a fake SimpleFIN server, to try bank sync without a bank:
//!
//!     cargo run --example fake_bank
//!
//! It uses the same settings as the real server, so point `STRAIGHTLINE_DATA_DIR` and
//! `STRAIGHTLINE_KEY_FILE` at a folder that you can delete.

use straightline::{config::Config, db, key::Key, simplefin::Client, web};

#[allow(dead_code)]
#[path = "../tests/common/bank.rs"]
mod bank;

use bank::{Bank, pending, posted};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let bank = Bank::open().await;
    bank.add_bank("C1", "First Prairie Bank");
    bank.add_bank("C2", "Northline Card");
    bank.add_bank("C3", "Lakeshore Credit Union");
    bank.add_account("C1", "A1", "Everyday Checking", "6480.22");
    bank.add_account("C1", "A2", "Emergency Savings", "11200.00");
    bank.add_account("C2", "A3", "Cash Back Card", "-1284.60");
    bank.add_account("C2", "A4", "Travel Card", "-155.62");
    bank.add_account("C2", "A5", "Blue Truck Loan", "9200.00");
    bank.set(
        "A1",
        vec![
            posted("1", 82, "-62.10", "CORNER MARKET 0231"),
            posted("2", 40, "-71.35", "CORNER MARKET 0231"),
            posted("3", 9, "4200.00", "PAYCHECK"),
            posted("4", 6, "-400.00", "TRANSFER TO SAVINGS"),
            posted("5", 4, "-350.00", "CARD PAYMENT"),
        ],
    );
    bank.set(
        "A2",
        vec![posted("1", 6, "400.00", "TRANSFER FROM CHECKING")],
    );
    bank.set(
        "A3",
        vec![
            posted("1", 12, "-17.99", "STREAMBOX"),
            posted("2", 3, "350.00", "PAYMENT THANK YOU"),
            pending("3", "-46.30", "FUEL STOP 88"),
        ],
    );
    bank.change(|i| {
        i.errors = vec![serde_json::json!({
            "code": "con.auth", "conn_id": "C3",
            "msg": "Connection to Lakeshore Credit Union may need attention."
        })]
    });

    let config = Config::from_env()?;
    let pool = db::open(&config).await?;
    let key = Key::load_or_create(&config.key_file)?;
    let address = (config.bind.clone(), config.port);
    let app = web::App::with_client(config, pool, key, Client::for_tests()).await?;
    println!("Setup token (make up another ending to get a new one):");
    println!("{}", bank.token("made-up-1"));
    println!("{}", bank.token("made-up-2"));
    println!("Listening on port {}", address.1);
    if let Some(code) = &app.setup_code {
        println!("Setup code  {code}");
    }
    let listener = tokio::net::TcpListener::bind(address).await?;
    axum::serve(listener, web::router(app)).await?;
    Ok(())
}
