//! CSV files. Every bank has its own columns, so this guesses what each one is, and people
//! can correct it. A value that can't be read exactly is reported, never guessed at.

use jiff::civil::Date;

use super::{CSV, Ids, Reading, tidy};
use crate::{
    import::Incoming,
    money::{Currency, Money},
};

/// What a column is used for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Use {
    Date,
    Payee,
    Amount,
    MoneyOut,
    MoneyIn,
    Category,
    /// Says "debit" or "credit" next to an amount without a sign.
    Direction,
    Nothing,
}

impl Use {
    pub const ALL: [Self; 8] = [
        Self::Date,
        Self::Payee,
        Self::Amount,
        Self::MoneyOut,
        Self::MoneyIn,
        Self::Category,
        Self::Direction,
        Self::Nothing,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Date => "date",
            Self::Payee => "payee",
            Self::Amount => "amount",
            Self::MoneyOut => "out",
            Self::MoneyIn => "in",
            Self::Category => "category",
            Self::Direction => "direction",
            Self::Nothing => "nothing",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|u| u.name() == name)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Date => "Date",
            Self::Payee => "Payee",
            Self::Amount => "Amount",
            Self::MoneyOut => "Money out",
            Self::MoneyIn => "Money in",
            Self::Category => "Category",
            Self::Direction => "Debit or credit",
            Self::Nothing => "Don’t import",
        }
    }
}

pub struct Row {
    pub line: u64,
    pub cells: Vec<String>,
    /// The row exactly as it is in the file.
    raw: String,
}

pub struct Table {
    pub header: Vec<String>,
    pub rows: Vec<Row>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choices {
    pub columns: Vec<Use>,
    /// 03/01 is January 3, not March 1.
    pub day_first: bool,
    /// Purchases have no minus sign, as in many credit card files.
    pub out_is_positive: bool,
}

pub fn parse(text: &str) -> Result<Table, &'static str> {
    let has_date = |row: &Row| row.cells.iter().any(|c| is_date(c));
    let rows = (*b",;\t|")
        .into_iter()
        .map(|delimiter| split(text, delimiter))
        .max_by_key(|rows| {
            rows.iter()
                .take(50)
                .filter(|r| r.cells.len() > 1 && has_date(r))
                .count()
        })
        .unwrap_or_default();
    // Some banks put a summary above the columns, and some leave out the column names.
    let first = rows
        .iter()
        .position(|r| r.cells.len() > 1 && has_date(r))
        .ok_or("There are no transactions in that file, or their dates can’t be read.")?;
    let width = rows[first].cells.len();
    let header = first
        .checked_sub(1)
        .map(|above| &rows[above].cells)
        .filter(|cells| cells.len() == width && cells.iter().filter(|c| !c.is_empty()).count() > 1);
    let header = (0..width)
        .map(|i| match header {
            Some(cells) if !cells[i].is_empty() => cells[i].clone(),
            _ => format!("Column {}", i + 1),
        })
        .collect();
    Ok(Table {
        header,
        rows: rows
            .into_iter()
            .skip(first)
            .filter(|r| r.cells.iter().any(|c| !c.is_empty()))
            .collect(),
    })
}

fn split(text: &str, delimiter: u8) -> Vec<Row> {
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .delimiter(delimiter)
        .from_reader(text.as_bytes());
    let mut rows = Vec::new();
    let mut record = csv::StringRecord::new();
    // Splitting valid text can't fail when rows may have any length.
    while reader.read_record(&mut record).unwrap_or(false) {
        let start = record.position().map_or(0, |p| p.byte()) as usize;
        let end = reader.position().byte() as usize;
        rows.push(Row {
            line: record.position().map_or(0, |p| p.line()),
            cells: record.iter().map(|c| c.trim().to_owned()).collect(),
            raw: text.get(start..end).unwrap_or_default().trim().to_owned(),
        });
    }
    rows
}

impl Table {
    fn column(&self, index: usize) -> impl Iterator<Item = &str> {
        self.rows
            .iter()
            .filter_map(move |r| r.cells.get(index))
            .map(String::as_str)
            .filter(|c| !c.is_empty())
    }

    /// Whether nearly all of a column passes. Files often end with a line that doesn't fit.
    fn mostly(&self, index: usize, test: impl Fn(&str) -> bool) -> bool {
        let (mut all, mut good) = (0, 0);
        for cell in self.column(index) {
            all += 1;
            good += usize::from(test(cell));
        }
        good > 0 && good * 10 >= all * 8
    }

    pub fn guess(&self) -> Choices {
        self.settle(self.guess_columns())
    }

    fn guess_columns(&self) -> Vec<Use> {
        let mut columns = vec![Use::Nothing; self.header.len()];
        let names: Vec<String> = self.header.iter().map(|h| h.to_lowercase()).collect();
        // The first column that passes, trying the most telling names first.
        let pick = |words: &[&str], taken: &[Use], test: &dyn Fn(usize) -> bool| {
            words.iter().find_map(|word| {
                (0..names.len())
                    .find(|&i| taken[i] == Use::Nothing && names[i].contains(word) && test(i))
            })
        };
        let dates = |i: usize| self.mostly(i, is_date);
        let numbers = |i: usize| self.mostly(i, |c| amount(c).is_some()) && !dates(i);
        let text = |i: usize| self.column(i).next().is_some() && !dates(i) && !numbers(i);

        if let Some(i) = pick(&["post", "date", ""], &columns, &dates) {
            columns[i] = Use::Date;
        }
        let single = pick(&["amount"], &columns, &|i| {
            numbers(i)
                && !["debit", "credit", "balance", "withdraw", "deposit"]
                    .iter()
                    .any(|w| names[i].contains(w))
        });
        if let Some(i) = single {
            columns[i] = Use::Amount;
        } else {
            let out = [
                "debit",
                "withdraw",
                "money out",
                "paid out",
                "charge",
                "spent",
            ];
            let into = [
                "credit", "deposit", "money in", "paid in", "payment", "received",
            ];
            if let Some(i) = pick(&out, &columns, &numbers) {
                columns[i] = Use::MoneyOut;
            }
            if let Some(i) = pick(&into, &columns, &numbers) {
                columns[i] = Use::MoneyIn;
            }
            let found = |u| columns.contains(&u);
            if !(found(Use::MoneyOut) || found(Use::MoneyIn)) {
                let any = |i: usize| numbers(i) && !names[i].contains("balance");
                if let Some(i) = pick(&["value", "sum", ""], &columns, &any) {
                    columns[i] = Use::Amount;
                }
            }
        }
        let unsigned = columns.iter().position(|u| *u == Use::Amount).filter(|&i| {
            self.column(i)
                .filter_map(amount)
                .all(|money| money.minor >= 0)
        });
        if unsigned.is_some()
            && let Some(i) = pick(&["type", "debit", "credit", ""], &columns, &|i| {
                self.mostly(i, |c| direction(c).is_some())
            })
        {
            columns[i] = Use::Direction;
        }
        let payees = [
            "description",
            "payee",
            "merchant",
            "name",
            "detail",
            "narrative",
            "memo",
        ];
        let payee = pick(&payees, &columns, &text).or_else(|| {
            // Without a telling name, it's the column with the most to say.
            (0..columns.len())
                .filter(|&i| columns[i] == Use::Nothing && text(i))
                .max_by_key(|&i| self.column(i).map(str::len).sum::<usize>())
        });
        if let Some(i) = payee {
            columns[i] = Use::Payee;
        }
        if let Some(i) = pick(&["category"], &columns, &text) {
            columns[i] = Use::Category;
        }
        columns
    }

    /// Works out the order of the dates and the sign of the amounts, for these columns.
    pub fn settle(&self, columns: Vec<Use>) -> Choices {
        let date = columns.iter().position(|u| *u == Use::Date);
        let fits = |day_first: bool| {
            date.map_or(0, |i| {
                self.column(i)
                    .filter(|c| parse_date(c, day_first).is_some())
                    .count()
            })
        };
        let amounts: Vec<Money> = columns
            .iter()
            .position(|u| *u == Use::Amount)
            .map(|i| self.column(i).filter_map(amount).collect())
            .unwrap_or_default();
        let positive = amounts.iter().filter(|m| m.minor > 0).count();
        Choices {
            // American dates, unless they can't be.
            day_first: fits(true) > fits(false),
            // People buy things more often than they get paid.
            out_is_positive: positive * 2 > amounts.len() && !columns.contains(&Use::Direction),
            columns,
        }
    }

    /// Whether the dates make sense both ways, so that only a person can tell.
    pub fn dates_are_ambiguous(&self, choices: &Choices) -> bool {
        let Some(i) = choices.columns.iter().position(|u| *u == Use::Date) else {
            return false;
        };
        let both = |c: &str| Some((parse_date(c, false)?, parse_date(c, true)?));
        let pairs: Option<Vec<_>> = self.column(i).filter(|c| is_date(c)).map(both).collect();
        pairs.is_some_and(|p| p.iter().any(|(a, b)| a != b))
    }

    /// The balance after the newest transaction, if a column has it. Each row has to follow
    /// from the one before it, so this can't be mistaken for something else.
    pub fn balance(&self, choices: &Choices) -> Option<(Date, Money)> {
        let rows: Option<Vec<(Date, i64, &Row)>> = self
            .rows
            .iter()
            .map(|row| {
                let (day, money, ..) = read_row(row, choices).ok()?;
                Some((day, money.minor, row))
            })
            .collect();
        let mut rows = rows.filter(|r| r.len() > 1)?;
        let unused = (0..choices.columns.len()).filter(|i| choices.columns[*i] == Use::Nothing);
        let unused: Vec<usize> = unused.collect();
        // Banks put either the oldest or the newest first.
        for _ in 0..2 {
            let in_order = rows.windows(2).all(|w| w[0].0 <= w[1].0);
            for column in unused.iter().filter(|_| in_order) {
                let held = |row: &Row| Some(amount(row.cells.get(*column)?)?.minor);
                let follows = |w: &[(Date, i64, &Row)]| {
                    let before = held(w[0].2)?.checked_add(w[1].1)?;
                    Some(before == held(w[1].2)?)
                };
                if rows.windows(2).all(|w| follows(w) == Some(true)) {
                    let (day, _, row) = rows.last()?;
                    return Some((*day, Money::usd(held(row)?)));
                }
            }
            rows.reverse();
        }
        None
    }

    pub fn read(&self, choices: &Choices) -> Reading {
        let mut reading = Reading::default();
        let mut ids = Ids::default();
        for row in &self.rows {
            match read_row(row, choices) {
                Ok((day, amount, description, category)) => reading.transactions.push(Incoming {
                    provider_id: ids.next(CSV.name, day, amount, &description),
                    day,
                    amount,
                    description,
                    pending: false,
                    category,
                    raw: row.raw.clone(),
                }),
                Err(problem) => reading.unread.push((row.line, problem)),
            }
        }
        reading
    }
}

impl Choices {
    /// What to fix before the file can be read, if anything.
    pub fn problem(&self) -> Option<&'static str> {
        let count = |u| self.columns.iter().filter(|c| **c == u).count();
        if count(Use::Date) != 1 {
            return Some("Choose one column for the date.");
        }
        if count(Use::Payee) != 1 {
            return Some("Choose one column for the payee.");
        }
        if count(Use::Category) > 1 {
            return Some("Choose one column for the category.");
        }
        let (out, into) = (count(Use::MoneyOut), count(Use::MoneyIn));
        match count(Use::Amount) {
            1 if out + into > 0 => Some("Use either Amount, or Money out and Money in."),
            1 if count(Use::Direction) > 1 => Some("Choose one column for debit or credit."),
            1 => None,
            0 if out > 1 || into > 1 => Some("Choose one column each for money out and money in."),
            0 if out + into == 0 => Some("Choose a column for the amount."),
            0 if count(Use::Direction) > 0 => Some("Debit or credit only works with Amount."),
            0 => None,
            _ => Some("Choose one column for the amount."),
        }
    }
}

type Fields = (Date, Money, String, Option<String>);

fn read_row(row: &Row, choices: &Choices) -> Result<Fields, &'static str> {
    let cell = |u: Use| {
        let i = choices.columns.iter().position(|c| *c == u)?;
        row.cells
            .get(i)
            .map(String::as_str)
            .filter(|c| !c.is_empty())
    };
    let day = cell(Use::Date)
        .and_then(|c| parse_date(c, choices.day_first))
        .ok_or("no date we can read")?;
    let number = |u: Use| match cell(u) {
        None => Ok(None),
        Some(c) => amount(c).map(Some).ok_or("an amount we can’t read"),
    };
    let minor = match number(Use::Amount)? {
        Some(money) => match cell(Use::Direction).map(direction) {
            Some(Some(Direction::Out)) => -money.minor.abs(),
            Some(Some(Direction::In)) => money.minor.abs(),
            Some(None) => return Err("neither debit nor credit"),
            None if choices.columns.contains(&Use::Direction) => {
                return Err("neither debit nor credit");
            }
            None if choices.out_is_positive => -money.minor,
            None => money.minor,
        },
        None => {
            // Banks leave the other column empty, or put a zero there.
            let used = |money: Option<Money>| money.map(|m| m.minor.abs()).filter(|m| *m != 0);
            match (used(number(Use::MoneyOut)?), used(number(Use::MoneyIn)?)) {
                (Some(out), None) => -out,
                (None, Some(into)) => into,
                (None, None) => return Err("no amount"),
                (Some(_), Some(_)) => return Err("money both in and out"),
            }
        }
    };
    let description = tidy(cell(Use::Payee).unwrap_or_default());
    let category = cell(Use::Category).map(str::to_owned);
    Ok((day, Money::usd(minor), description, category))
}

enum Direction {
    In,
    Out,
}

fn direction(text: &str) -> Option<Direction> {
    match text.to_lowercase().as_str() {
        "debit" | "dr" | "d" | "withdrawal" | "sale" | "purchase" => Some(Direction::Out),
        "credit" | "cr" | "c" | "deposit" | "payment" | "return" | "refund" => Some(Direction::In),
        _ => None,
    }
}

/// Reads `-71.18`, `$1,204.00`, `(12.00)`, `12.00-` and the like.
fn amount(text: &str) -> Option<Money> {
    let mut text: String = text
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '$')
        .map(|c| if c == '−' { '-' } else { c })
        .collect();
    if let Some(inside) = text.strip_prefix('(').and_then(|t| t.strip_suffix(')')) {
        text = format!("-{inside}");
    } else if let Some(number) = text.strip_suffix('-') {
        text = format!("-{number}");
    }
    let whole = text.split('.').next()?.trim_start_matches(['-', '+']);
    if whole.contains(',') {
        // Only as thousands. Reading 12,50 as 1250 would be far worse than not reading it.
        let mut groups = whole.split(',');
        let first = groups.next()?;
        if first.is_empty() || first.len() > 3 || groups.any(|g| g.len() != 3) {
            return None;
        }
        text = text.replace(',', "");
    }
    // i64::MIN has no positive counterpart, and no bank has it either.
    Money::parse(&text, Currency::USD)
        .ok()
        .filter(|m| m.minor != i64::MIN)
}

fn is_date(text: &str) -> bool {
    parse_date(text, false).is_some() || parse_date(text, true).is_some()
}

fn parse_date(text: &str, day_first: bool) -> Option<Date> {
    if text.len() == 8 && text.bytes().all(|b| b.is_ascii_digit()) {
        return date(&text[..4], &text[4..6], &text[6..]);
    }
    let mut parts = text
        .split(|c: char| c.is_whitespace() || "/-.,T".contains(c))
        .filter(|p| !p.is_empty());
    let (a, b, c) = (parts.next()?, parts.next()?, parts.next()?);
    // A time may follow, and nothing else.
    if parts.next().is_some_and(|p| !p.contains(':')) {
        return None;
    }
    if a.len() == 4 {
        date(a, b, c)
    } else if month(a).is_some() || !(day_first || month(b).is_some()) {
        date(c, a, b)
    } else {
        date(c, b, a)
    }
}

fn month(text: &str) -> Option<i8> {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let name = text.get(..3)?.to_lowercase();
    text.bytes()
        .all(|b| b.is_ascii_alphabetic())
        .then(|| MONTHS.iter().position(|m| *m == name))?
        .map(|i| i as i8 + 1)
}

fn date(year: &str, month_text: &str, day: &str) -> Option<Date> {
    let digits = |t: &str| t.bytes().all(|b| b.is_ascii_digit());
    if !digits(year) || !digits(day) || day.len() > 2 {
        return None;
    }
    let year: i16 = match year.len() {
        2 => 2000 + year.parse::<i16>().ok()?,
        4 => year.parse().ok()?,
        _ => return None,
    };
    let month = month(month_text).or_else(|| month_text.parse().ok())?;
    (1970..=2100)
        .contains(&year)
        .then(|| Date::new(year, month, day.parse().ok()?).ok())?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> (Table, Choices, Vec<(String, i64, String)>) {
        let table = parse(text).unwrap();
        let choices = table.guess();
        assert_eq!(choices.problem(), None, "{choices:?}");
        let rows = table
            .read(&choices)
            .transactions
            .into_iter()
            .map(|t| (t.day.to_string(), t.amount.minor, t.description))
            .collect();
        (table, choices, rows)
    }

    fn row(day: &str, cents: i64, payee: &str) -> (String, i64, String) {
        (day.into(), cents, payee.into())
    }

    #[test]
    fn a_running_balance_has_to_add_up() {
        let up = "Date,Description,Amount,Balance\n1/3/2026,A,-96.00,\"5,212.40\"\n\
            1/5/2026,B,-71.18,\"5,141.22\"\n1/5/2026,C,100.00,\"5,241.22\"\n";
        let read = |text: &str| {
            let table = parse(text).unwrap();
            table
                .balance(&table.guess())
                .map(|(day, m)| (day.to_string(), m.minor))
        };
        let expected = Some(("2026-01-05".to_owned(), 524_122));
        assert_eq!(read(up), expected);
        let mut lines: Vec<&str> = up.lines().collect();
        lines[1..].reverse();
        assert_eq!(read(&lines.join("\n")), expected);
        // Something else that looks like an amount isn't a balance.
        assert_eq!(read(&up.replace("5,141.22", "5,141.23")), None);
        assert_eq!(read(&up.replace("5,141.22", "")), None);
    }

    #[test]
    fn reads_the_file_in_the_design() {
        let (table, choices, rows) = read(
            "Posted Date,Description,Amount,Running Bal.\n\
             01/03/2026,ANNUAL PLAN CLOUDPRESS,-96.00,\"5,212.40\"\n\
             01/05/2026,\"CORNER  MARKET, 0231\",-71.18,\"5,141.22\"\n\
             01/09/2026,PAYROLL DEPOSIT,4200.00,\"9,341.22\"\n",
        );
        use Use::*;
        assert_eq!(choices.columns, [Date, Payee, Amount, Nothing]);
        assert!(!choices.out_is_positive);
        assert_eq!(
            rows,
            [
                row("2026-01-03", -9600, "ANNUAL PLAN CLOUDPRESS"),
                row("2026-01-05", -7118, "CORNER MARKET, 0231"),
                row("2026-01-09", 420_000, "PAYROLL DEPOSIT"),
            ]
        );
        assert_eq!(
            table.rows[1].raw,
            "01/05/2026,\"CORNER  MARKET, 0231\",-71.18,\"5,141.22\""
        );
    }

    #[test]
    fn reads_card_files_where_purchases_are_positive() {
        let (_, choices, rows) = read(
            "Date,Description,Amount\n\
             12/21/2026,NOODLE HOUSE,62.40\n12/20/2026,FUEL STOP,46.30\n\
             12/15/2026,PAYMENT THANK YOU,-500.00\n",
        );
        assert!(choices.out_is_positive);
        assert_eq!(rows[0].1, -6240);
        assert_eq!(rows[2].1, 50_000);
    }

    #[test]
    fn reads_separate_columns_for_money_in_and_out() {
        let (_, choices, rows) = read(
            "Transaction Date,Posted Date,Card No.,Description,Category,Debit,Credit\n\
             2026-12-19,2026-12-21,1234,NOODLE HOUSE,Dining,62.40,\n\
             2026-12-14,2026-12-15,1234,PAYMENT,Payment,,500.00\n",
        );
        use Use::*;
        assert_eq!(
            choices.columns,
            [Nothing, Date, Nothing, Payee, Category, MoneyOut, MoneyIn]
        );
        assert_eq!(
            rows,
            [
                row("2026-12-21", -6240, "NOODLE HOUSE"),
                row("2026-12-15", 50_000, "PAYMENT"),
            ]
        );
    }

    #[test]
    fn reads_unsigned_amounts_with_a_debit_or_credit_column() {
        let (_, choices, rows) = read(
            "Date,Description,Amount,Transaction Type\n\
             12/21/2026,NOODLE HOUSE,62.40,debit\n12/22/2026,PAYCHECK,4200.00,credit\n",
        );
        assert_eq!(choices.columns[3], Use::Direction);
        assert_eq!((rows[0].1, rows[1].1), (-6240, 420_000));
    }

    #[test]
    fn reads_files_without_names_or_with_a_summary_on_top() {
        let (table, _, rows) =
            read("\"12/21/2026\",\"-62.40\",\"*\",\"\",\"NOODLE HOUSE SPRINGFIELD\"\n");
        assert_eq!(table.header[0], "Column 1");
        assert_eq!(rows, [row("2026-12-21", -6240, "NOODLE HOUSE SPRINGFIELD")]);

        let (table, choices, rows) = read(
            "Description,,Summary Amt.\n\
             Beginning balance as of 12/01/2026,,\"5,212.40\"\n\n\
             Date,Description,Amount,Running Bal.\n\
             12/01/2026,Beginning balance as of 12/01/2026,,\"5,212.40\"\n\
             12/21/2026,NOODLE HOUSE,-62.40,\"5,150.00\"\n",
        );
        assert_eq!(table.header[3], "Running Bal.");
        assert_eq!(rows, [row("2026-12-21", -6240, "NOODLE HOUSE")]);
        // The line without an amount is reported, not dropped in silence.
        assert_eq!(table.read(&choices).unread, [(5, "no amount")]);
    }

    #[test]
    fn reads_other_separators() {
        for d in [';', '\t', '|'] {
            let text = format!("Date{d}Payee{d}Amount\n12/21/2026{d}Tea, green{d}-3.50\n");
            assert_eq!(read(&text).2, [row("2026-12-21", -350, "Tea, green")]);
        }
    }

    #[test]
    fn works_out_which_part_of_a_date_is_the_month() {
        let (table, choices, _) = read("Date,Payee,Amount\n03/01/2026,a,-1\n25/01/2026,b,-1\n");
        assert!(choices.day_first);
        assert!(!table.dates_are_ambiguous(&choices));
        let (table, mut choices, _) = read("Date,Payee,Amount\n03/01/2026,a,-1\n");
        assert!(!choices.day_first);
        assert!(table.dates_are_ambiguous(&choices));
        choices.day_first = true;
        let day = table.read(&choices).transactions[0].day;
        assert_eq!(day.to_string(), "2026-01-03");
    }

    #[test]
    fn reads_the_ways_that_banks_write_dates() {
        for text in [
            "2026-01-03",
            "01/03/2026",
            "1/3/26",
            "01-03-2026",
            "Jan 3, 2026",
            "3 January 2026",
            "03-Jan-26",
            "20260103",
            "2026-01-03T14:05:00Z",
            "01/03/2026 14:05",
        ] {
            let day = parse_date(text, false).unwrap_or_else(|| panic!("{text}"));
            assert_eq!(day.to_string(), "2026-01-03", "{text}");
        }
        for text in [
            "",
            "13/13/2026",
            "02/30/2026",
            "12.50",
            "1,204.00",
            "1234",
            "Jan 2026",
        ] {
            assert!(!is_date(text), "{text}");
        }
    }

    #[test]
    fn reads_the_ways_that_banks_write_amounts() {
        for (text, cents) in [
            ("$1,204.00", 120_400),
            ("-$71.18", -7118),
            ("($12.00)", -1200),
            ("12.00-", -1200),
            ("−5", -500),
            ("+4200.00", 420_000),
            ("$ 5.5", 550),
            ("1,234,567.89", 123_456_789),
        ] {
            assert_eq!(amount(text).map(|m| m.minor), Some(cents), "{text}");
        }
        for text in [
            "12,50", "1.234,56", "1,23,456", "abc", "", "-", "1.005", ",123",
        ] {
            assert_eq!(amount(text), None, "{text}");
        }
    }

    #[test]
    fn equal_rows_get_ids_that_stay_the_same_in_the_next_file() {
        let ids = |text: &str| -> Vec<String> {
            let table = parse(text).unwrap();
            let read = table.read(&table.guess());
            read.transactions
                .into_iter()
                .map(|t| t.provider_id)
                .collect()
        };
        let a = ids("Date,Payee,Amount\n12/21/2026,Tea,-3\n12/21/2026,Tea,-3\n");
        let b = ids(
            "Date,Payee,Amount\n12/22/2026,Pie,-4\n12/21/2026,Tea,-3.00\n12/21/2026,Tea,-3.00\n",
        );
        assert_ne!(a[0], a[1]);
        assert_eq!(a[..], b[1..]);
    }

    #[test]
    fn says_what_is_missing() {
        use Use::*;
        for (columns, ok) in [
            (vec![Date, Payee, Amount], true),
            (vec![Date, Payee, MoneyOut], true),
            (vec![Date, Payee, MoneyOut, MoneyIn], true),
            (vec![Date, Payee, Amount, Direction], true),
            (vec![Date, Payee], false),
            (vec![Payee, Amount], false),
            (vec![Date, Date, Payee, Amount], false),
            (vec![Date, Amount], false),
            (vec![Date, Payee, Amount, MoneyIn], false),
            (vec![Date, Payee, MoneyOut, Direction], false),
        ] {
            let choices = Choices {
                columns,
                day_first: false,
                out_is_positive: false,
            };
            assert_eq!(choices.problem().is_none(), ok, "{:?}", choices.columns);
        }
    }
}
