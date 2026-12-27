mod common;

use axum::http::StatusCode;
use common::{Browser, Page, Server, between};
use sqlx::SqlitePool;

const CSV: &str = "Posted Date,Description,Amount,Running Bal.\n\
    01/03/2026,ANNUAL PLAN CLOUDPRESS,-96.00,\"5,212.40\"\n\
    01/05/2026,CORNER MARKET 0231,-71.18,\"5,141.22\"\n\
    01/05/2026,CORNER MARKET 0231,-71.18,\"5,070.04\"\n\
    01/09/2026,PAYROLL DEPOSIT,4200.00,\"9,270.04\"\n";

fn ofx(kind: &str, id: &str, balance: &str) -> String {
    format!(
        "<STMTRS><CURDEF>USD<BANKACCTFROM><ACCTID>{id}<ACCTTYPE>{kind}</BANKACCTFROM>\
         <BANKTRANLIST><STMTTRN><DTPOSTED>20260105<TRNAMT>-71.18<FITID>1\
         <NAME>Corner Market</STMTTRN></BANKTRANLIST>\
         <LEDGERBAL><BALAMT>{balance}<DTASOF>20260109</LEDGERBAL></STMTRS>"
    )
}

/// Posts the review form, with the token from its page.
async fn answer(jon: &mut Browser, path: &str, fields: &[(&str, &str)]) -> Page {
    jon.submit(path, path, fields).await
}

async fn number(db: &SqlitePool, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(db).await.unwrap()
}

fn ready_to_add(page: &Page) -> &str {
    between(&page.body, "Ready to add</span><b>", "</b>").expect("no total")
}

const NEW: [(&str, &str); 4] = [
    ("account0", "new"),
    ("name0", "Everyday Checking"),
    ("kind0", "checking"),
    ("go", "yes"),
];

#[tokio::test]
async fn a_csv_file_can_be_imported_twice() {
    let server = Server::start().await;
    let db = &server.app.db;
    let mut jon = server.ready().await;
    let review = jon.upload("checking-2026.csv", CSV.as_bytes()).await;
    let path = review.location().to_owned();
    let page = jon.get(&path).await;
    assert_eq!(ready_to_add(&page), "4");
    assert!(page.body.contains("checking-2026.csv"));
    // Looking at it saved nothing.
    assert_eq!(number(db, "SELECT COUNT(*) FROM accounts").await, 0);

    let done = answer(&mut jon, &path, &NEW).await;
    assert_eq!(done.location(), "/plan?added=4&skipped=0");
    let home = jon.get(done.location()).await;
    assert!(home.body.contains("4 transactions added."));
    assert!(!home.body.contains("Bring in your money"));
    let sum = "SELECT SUM(amount) FROM transactions";
    assert_eq!(number(db, sum).await, 420_000 - 9600 - 2 * 7118);
    // The file itself is gone, and the original rows are kept.
    assert_eq!(number(db, "SELECT COUNT(*) FROM uploads").await, 0);
    let raw = "SELECT COUNT(*) FROM imported_records WHERE raw LIKE '01/05/2026,CORNER%'";
    assert_eq!(number(db, raw).await, 2);

    // A later download overlaps, and has one more row. The account is found by itself.
    let more = format!("{CSV}01/12/2026,FUEL STOP 88,-39.05,\"9,230.99\"\n");
    let review = jon.upload("checking-2026.csv", more.as_bytes()).await;
    let path = review.location().to_owned();
    let page = jon.get(&path).await;
    assert_eq!(ready_to_add(&page), "1");
    assert!(
        page.body
            .contains(r#"<option value="1" selected>Everyday Checking"#)
    );
    let done = answer(&mut jon, &path, &[("account0", "1"), ("go", "yes")]).await;
    assert_eq!(done.location(), "/plan?added=1&skipped=4");
    assert_eq!(number(db, "SELECT COUNT(*) FROM transactions").await, 5);
}

#[tokio::test]
async fn corrected_columns_are_used() {
    let server = Server::start().await;
    let mut jon = server.ready().await;
    let file = "When,Who,Where,Amount\n03/01/2026,Tea,Springfield,3.00\n";
    let path = jon.upload("a.csv", file.as_bytes()).await;
    let path = path.location().to_owned();
    let mut fields = vec![
        ("column0", "date"),
        ("column1", "nothing"),
        ("column2", "payee"),
        ("column3", "amount"),
        ("out", "negative"),
        ("dates", "day"),
        ("account0", "new"),
        ("name0", "Cash"),
        ("kind0", "other"),
    ];
    // Without "go" it only shows the page again, with the answers kept.
    let page = answer(&mut jon, &path, &fields).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains(r#"value="day" selected"#));
    assert!(page.body.contains(r#"value="Cash""#));
    fields.push(("go", "yes"));
    answer(&mut jon, &path, &fields).await.location();
    let row: (String, i64, String) =
        sqlx::query_as("SELECT day, amount, description FROM transactions")
            .fetch_one(&server.app.db)
            .await
            .unwrap();
    assert_eq!(row, ("2026-01-03".into(), 300, "Springfield".into()));
}

#[tokio::test]
async fn nothing_is_imported_until_the_answers_make_sense() {
    let server = Server::start().await;
    let mut jon = server.ready().await;
    let first = jon.upload("a.csv", CSV.as_bytes()).await;
    let first = first.location().to_owned();
    let nameless = [("account0", "new"), ("name0", " "), ("go", "yes")];
    let page = answer(&mut jon, &first, &nameless).await;
    assert_eq!(page.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(page.body.contains("Give the account a name."));
    let columns = [
        ("column0", "nothing"),
        ("column1", "payee"),
        ("column2", "amount"),
        ("column3", "nothing"),
    ];
    let page = answer(&mut jon, &first, &[&columns[..], &NEW].concat()).await;
    assert_eq!(page.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(page.body.contains("Choose one column for the date."));
    assert_eq!(
        number(&server.app.db, "SELECT COUNT(*) FROM accounts").await,
        0
    );

    // With an account there already, an unrelated file has to be told where to go.
    answer(&mut jon, &first, &NEW).await.location();
    let other = "Date,Payee,Amount\n02/02/2026,Pie,-4.00\n";
    let path = jon.upload("b.csv", other.as_bytes()).await;
    let path = path.location().to_owned();
    for account in ["", "99", "x"] {
        let page = answer(&mut jon, &path, &[("account0", account), ("go", "yes")]).await;
        assert_eq!(page.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(page.body.contains("Choose which account to add to."));
    }
}

#[tokio::test]
async fn an_ofx_file_with_two_accounts_brings_balances() {
    let server = Server::start().await;
    let db = &server.app.db;
    let mut jon = server.ready().await;
    // The CSV has this purchase twice, so one of them matches the OFX one.
    let path = jon.upload("a.csv", CSV.as_bytes()).await;
    let path = path.location().to_owned();
    answer(&mut jon, &path, &NEW).await.location();

    let file = format!(
        "OFXHEADER:100\n<OFX>{}{}</OFX>",
        ofx("CHECKING", "00001234", "9270.04"),
        ofx("SAVINGS", "00005678", "11200")
    );
    let fields = [
        ("account0", "1"),
        ("account1", "new"),
        ("name1", "Emergency Savings"),
        ("kind1", "savings"),
        ("go", "yes"),
    ];
    for expected in ["/plan?added=1&skipped=1", "/plan?added=0&skipped=2"] {
        let path = jon.upload("download.qfx", file.as_bytes()).await;
        let path = path.location().to_owned();
        let page = jon.get(&path).await;
        assert!(page.body.contains("Checking, ending in 1234"));
        assert!(page.body.contains("Balance $11,200.00 on January 9"));
        let mut fields = fields.to_vec();
        if expected.contains("added=0") {
            fields[1] = ("account1", "2");
        }
        assert_eq!(answer(&mut jon, &path, &fields).await.location(), expected);
    }
    let page = jon.get("/accounts").await;
    assert!(page.body.contains("$9,270.04") && page.body.contains("$11,200.00"));
    let page = jon.get("/plan?added=1&skipped=1").await;
    assert!(page.body.contains("1 transaction added. 1 already here"));
    let page = jon.get("/plan?added=0&skipped=2").await;
    assert!(page.body.contains("Nothing new in that file."));
    assert_eq!(number(db, "SELECT COUNT(*) FROM transactions").await, 5);
}

#[tokio::test]
async fn files_that_can_not_be_used_are_refused() {
    let server = Server::start().await;
    let mut jon = server.ready().await;
    for (content, words) in [
        (&b"PK\x03\x04"[..], "Save it as CSV first"),
        (b"", "empty"),
        (b"hello", "no transactions"),
    ] {
        let page = jon.upload("x.csv", content).await;
        assert_eq!(page.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(page.body.contains(words), "{words}");
    }
    let page = jon.upload("", b"").await;
    assert!(page.body.contains("Choose a file first."));
    let huge = vec![b'a'; 11 * 1024 * 1024];
    let page = jon.upload("x.csv", &huge).await;
    assert_eq!(page.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(
        number(&server.app.db, "SELECT COUNT(*) FROM uploads").await,
        0
    );
}

#[tokio::test]
async fn uploads_need_a_login_and_a_token() {
    let server = Server::start().await;
    let mut jon = server.ready().await;
    let page = jon.upload_with("wrong", "a.csv", CSV.as_bytes()).await;
    assert_eq!(page.status, StatusCode::FORBIDDEN);
    let mut stranger = server.browser();
    let token = stranger.get("/sign-in").await.token();
    let page = stranger.upload_with(&token, "a.csv", CSV.as_bytes()).await;
    assert_eq!(page.location(), "/sign-in");
    for path in ["/import", "/import/1"] {
        assert_eq!(stranger.get(path).await.location(), "/sign-in");
    }
    assert_eq!(
        number(&server.app.db, "SELECT COUNT(*) FROM uploads").await,
        0
    );
}

#[tokio::test]
async fn text_from_files_is_escaped_and_cancelling_deletes_the_file() {
    let server = Server::start().await;
    let mut jon = server.ready().await;
    let file = "Date,<b>Payee,Amount\n01/01/2026,<script>x</script>,-1\n";
    let path = jon.upload("<i>.csv", file.as_bytes()).await;
    let path = path.location().to_owned();
    let page = jon.get(&path).await;
    for bad in ["<script>x", "<b>Payee", "<i>.csv"] {
        assert!(!page.body.contains(bad), "{bad}");
    }
    let cancel = format!("{path}/cancel");
    assert_eq!(jon.submit(&path, &cancel, &[]).await.location(), "/import");
    assert_eq!(jon.get(&path).await.status, StatusCode::GONE);
    let token = jon.get("/import").await.token();
    let again = jon.post(&path, &[("csrf", &token), ("go", "yes")]).await;
    assert_eq!(again.status, StatusCode::GONE);
}
