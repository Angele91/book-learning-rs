//! Numbers as words, for the phonemizers. Whole numbers below a trillion;
//! longer digit runs are read digit by digit.

const ES_UNITS: [&str; 30] = [
    "cero", "uno", "dos", "tres", "cuatro", "cinco", "seis", "siete", "ocho", "nueve", "diez", "once", "doce", "trece",
    "catorce", "quince", "dieciséis", "diecisiete", "dieciocho", "diecinueve", "veinte", "veintiuno", "veintidós",
    "veintitrés", "veinticuatro", "veinticinco", "veintiséis", "veintisiete", "veintiocho", "veintinueve",
];
const ES_TENS: [&str; 10] =
    ["", "", "veinte", "treinta", "cuarenta", "cincuenta", "sesenta", "setenta", "ochenta", "noventa"];
const ES_HUNDREDS: [&str; 10] = [
    "", "ciento", "doscientos", "trescientos", "cuatrocientos", "quinientos", "seiscientos", "setecientos",
    "ochocientos", "novecientos",
];

/// `digits` in Spanish words.
pub fn es_number(digits: &str) -> String {
    let digits = digits.trim_start_matches('0');
    if digits.is_empty() {
        return "cero".into();
    }
    match digits.parse::<u64>() {
        Ok(n) if n < 1_000_000_000_000 => es(n),
        _ => digits.chars().map(|d| ES_UNITS[d.to_digit(10).unwrap_or(0) as usize]).collect::<Vec<_>>().join(" "),
    }
}

fn es(n: u64) -> String {
    match n {
        0..=29 => ES_UNITS[n as usize].into(),
        30..=99 => {
            let (t, u) = (n / 10, n % 10);
            if u == 0 { ES_TENS[t as usize].into() } else { format!("{} y {}", ES_TENS[t as usize], ES_UNITS[u as usize]) }
        }
        100 => "cien".into(),
        101..=999 => {
            let rest = n % 100;
            let h = ES_HUNDREDS[(n / 100) as usize];
            if rest == 0 { h.into() } else { format!("{h} {}", es(rest)) }
        }
        1_000..=999_999 => {
            let (th, rest) = (n / 1000, n % 1000);
            let head = if th == 1 { "mil".to_string() } else { format!("{} mil", apocope(&es(th))) };
            if rest == 0 { head } else { format!("{head} {}", es(rest)) }
        }
        _ => {
            let (m, rest) = (n / 1_000_000, n % 1_000_000);
            let head = if m == 1 { "un millón".to_string() } else { format!("{} millones", apocope(&es(m))) };
            if rest == 0 { head } else { format!("{head} {}", es(rest)) }
        }
    }
}

/// «uno» before a noun: «veintiún mil», «un millón».
fn apocope(s: &str) -> String {
    if let Some(head) = s.strip_suffix("veintiuno") {
        format!("{head}veintiún")
    } else if let Some(head) = s.strip_suffix("uno") {
        format!("{head}un")
    } else {
        s.to_string()
    }
}

const EN_UNITS: [&str; 20] = [
    "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve",
    "thirteen", "fourteen", "fifteen", "sixteen", "seventeen", "eighteen", "nineteen",
];
const EN_TENS: [&str; 10] = ["", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety"];

/// `digits` in English words; four digits from 1100 to 1999 and 2010 on
/// read as years («nineteen ninety»).
pub fn en_number(digits: &str) -> String {
    let trimmed = digits.trim_start_matches('0');
    if trimmed.is_empty() {
        return "zero".into();
    }
    match trimmed.parse::<u64>() {
        Ok(n) if digits.len() == 4 && ((1100..2000).contains(&n) || (2010..2100).contains(&n)) && n % 100 != 0 => {
            format!("{} {}", en(n / 100), if n % 100 < 10 { format!("oh {}", en(n % 100)) } else { en(n % 100) })
        }
        Ok(n) if n < 1_000_000_000_000 => en(n),
        _ => trimmed.chars().map(|d| EN_UNITS[d.to_digit(10).unwrap_or(0) as usize]).collect::<Vec<_>>().join(" "),
    }
}

fn en(n: u64) -> String {
    let scale = |n: u64, size: u64, name: &str| {
        let (head, rest) = (n / size, n % size);
        if rest == 0 { format!("{} {name}", en(head)) } else { format!("{} {name} {}", en(head), en(rest)) }
    };
    match n {
        0..=19 => EN_UNITS[n as usize].into(),
        20..=99 => {
            let (t, u) = (n / 10, n % 10);
            if u == 0 { EN_TENS[t as usize].into() } else { format!("{} {}", EN_TENS[t as usize], EN_UNITS[u as usize]) }
        }
        100..=999 => scale(n, 100, "hundred"),
        1_000..=999_999 => scale(n, 1_000, "thousand"),
        1_000_000..=999_999_999 => scale(n, 1_000_000, "million"),
        _ => scale(n, 1_000_000_000, "billion"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spanish() {
        assert_eq!(es_number("1890"), "mil ochocientos noventa");
        assert_eq!(es_number("21000"), "veintiún mil");
        assert_eq!(es_number("100"), "cien");
        assert_eq!(es_number("101"), "ciento uno");
        assert_eq!(es_number("45"), "cuarenta y cinco");
        assert_eq!(es_number("2000000"), "dos millones");
        assert_eq!(es_number("1000001"), "un millón uno");
    }

    #[test]
    fn english() {
        assert_eq!(en_number("1890"), "eighteen ninety");
        assert_eq!(en_number("1905"), "nineteen oh five");
        assert_eq!(en_number("2000"), "two thousand");
        assert_eq!(en_number("342"), "three hundred forty two");
        assert_eq!(en_number("15"), "fifteen");
    }
}
