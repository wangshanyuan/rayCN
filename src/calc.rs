//! 简易计算器：支持 + - * / % ^、括号、小数、负号、常量 pi / e，
//! 以及 sqrt sin cos tan ln log abs 函数。中文全角符号（× ÷ （ ））会自动转换。

pub fn eval_if_expr(input: &str) -> Option<f64> {
    let s = normalize(input);
    if s.is_empty() {
        return None;
    }
    let has_digit = s.chars().any(|c| c.is_ascii_digit()) || s.contains("pi");
    let has_op = s
        .chars()
        .any(|c| matches!(c, '+' | '-' | '*' | '/' | '%' | '^' | '('));
    if !has_digit || !has_op {
        return None;
    }
    let v = Parser {
        c: s.chars().collect(),
        i: 0,
    }
    .parse()?;
    if v.is_finite() {
        Some(v)
    } else {
        None
    }
}

pub fn format_num(v: f64) -> String {
    if v == 0.0 {
        return "0".into();
    }
    if v.fract() == 0.0 && v.abs() < 1e15 {
        return format!("{}", v as i64);
    }
    if v.abs() < 1e-6 || v.abs() >= 1e15 {
        return format!("{v:e}");
    }
    let s = format!("{v:.10}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn normalize(input: &str) -> String {
    let mut out = String::new();
    for c in input.trim().chars() {
        match c {
            '×' | '✕' => out.push('*'),
            '÷' => out.push('/'),
            '（' => out.push('('),
            '）' => out.push(')'),
            '＋' => out.push('+'),
            '－' | '—' => out.push('-'),
            '＾' => out.push('^'),
            '，' | ',' => {}
            '　' => out.push(' '),
            c => out.extend(c.to_lowercase()),
        }
    }
    let out = out.replace("**", "^");
    out.trim_end_matches(|c: char| c == '=' || c.is_whitespace())
        .to_string()
}

struct Parser {
    c: Vec<char>,
    i: usize,
}

impl Parser {
    fn peek(&mut self) -> Option<char> {
        while self.i < self.c.len() && self.c[self.i].is_whitespace() {
            self.i += 1;
        }
        self.c.get(self.i).copied()
    }

    fn eat(&mut self, ch: char) -> bool {
        if self.peek() == Some(ch) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn parse(mut self) -> Option<f64> {
        let v = self.expr()?;
        if self.peek().is_some() {
            return None;
        }
        Some(v)
    }

    fn expr(&mut self) -> Option<f64> {
        let mut v = self.term()?;
        loop {
            if self.eat('+') {
                v += self.term()?;
            } else if self.eat('-') {
                v -= self.term()?;
            } else {
                return Some(v);
            }
        }
    }

    fn term(&mut self) -> Option<f64> {
        let mut v = self.unary()?;
        loop {
            if self.eat('*') {
                v *= self.unary()?;
            } else if self.eat('/') {
                v /= self.unary()?;
            } else if self.eat('%') {
                v %= self.unary()?;
            } else {
                return Some(v);
            }
        }
    }

    fn unary(&mut self) -> Option<f64> {
        if self.eat('-') {
            return Some(-self.unary()?);
        }
        if self.eat('+') {
            return self.unary();
        }
        self.power()
    }

    fn power(&mut self) -> Option<f64> {
        let base = self.primary()?;
        if self.eat('^') {
            let exp = self.unary()?;
            return Some(base.powf(exp));
        }
        Some(base)
    }

    fn primary(&mut self) -> Option<f64> {
        let c = self.peek()?;

        if c == '(' {
            self.i += 1;
            let v = self.expr()?;
            if !self.eat(')') {
                return None;
            }
            return Some(v);
        }

        if c.is_ascii_digit() || c == '.' {
            let start = self.i;
            while self.i < self.c.len() && (self.c[self.i].is_ascii_digit() || self.c[self.i] == '.') {
                self.i += 1;
            }
            let s: String = self.c[start..self.i].iter().collect();
            return s.parse().ok();
        }

        if c.is_ascii_alphabetic() {
            let start = self.i;
            while self.i < self.c.len() && self.c[self.i].is_ascii_alphabetic() {
                self.i += 1;
            }
            let name: String = self.c[start..self.i].iter().collect();
            match name.as_str() {
                "pi" => return Some(std::f64::consts::PI),
                "e" => return Some(std::f64::consts::E),
                _ => {}
            }
            if !self.eat('(') {
                return None;
            }
            let a = self.expr()?;
            if !self.eat(')') {
                return None;
            }
            return match name.as_str() {
                "sqrt" => Some(a.sqrt()),
                "sin" => Some(a.sin()),
                "cos" => Some(a.cos()),
                "tan" => Some(a.tan()),
                "ln" => Some(a.ln()),
                "log" => Some(a.log10()),
                "abs" => Some(a.abs()),
                _ => None,
            };
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic() {
        assert_eq!(eval_if_expr("1+2*3"), Some(7.0));
        assert_eq!(eval_if_expr("(1+2)*3"), Some(9.0));
        assert_eq!(eval_if_expr("2^10"), Some(1024.0));
        assert_eq!(eval_if_expr("-2^2"), Some(-4.0));
        assert_eq!(eval_if_expr("10 ÷ 4"), Some(2.5));
        assert_eq!(eval_if_expr("3×（2+1）="), Some(9.0));
        assert_eq!(eval_if_expr("sqrt(16)+1"), Some(5.0));
        assert_eq!(eval_if_expr("123"), None);
        assert_eq!(eval_if_expr("微信"), None);
        assert_eq!(eval_if_expr("1/0"), None);
    }

    #[test]
    fn format() {
        assert_eq!(format_num(7.0), "7");
        assert_eq!(format_num(2.5), "2.5");
        assert_eq!(format_num(1.0 / 3.0), "0.3333333333");
    }
}
