//! Exact arithmetic for short, explicit Assistant questions.

const MAX_QUESTION_BYTES: usize = 192;
const MAX_EQUATION_BYTES: usize = 96;
const MAX_OPERATIONS: u8 = 24;
const MAX_NESTING: u8 = 8;
const MAX_DECIMAL_PLACES: usize = 18;

/// The parsed expression and its exact value.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Calculation {
    equation: String,
    value: String,
}

impl Calculation {
    /// Display the expression and its result as a sentence of at most 96 bytes.
    #[must_use]
    pub fn equation(&self) -> String {
        self.equation.clone()
    }

    /// Return the exact integer, terminating decimal, or reduced fraction.
    #[must_use]
    pub fn value(&self) -> &str {
        &self.value
    }
}

/// Evaluate an isolated arithmetic expression or an explicit question about one.
///
/// All input must match the arithmetic grammar. Bare numeric literals require a
/// question wrapper so that a standalone numeric identifier stays available to
/// other Assistant routes. Overflow, zero division and budget overflow return
/// `None`.
#[must_use]
pub fn calculate(question: &str) -> Option<Calculation> {
    if question.len() > MAX_QUESTION_BYTES {
        return None;
    }
    let question = question.trim_ascii();
    let question = question.strip_suffix(['?', '.']).unwrap_or(question);
    let wrapped = ["what is", "what's", "calculate", "compute", "evaluate"]
        .iter()
        .find_map(|prefix| {
            let (lead, rest) = question.split_at_checked(prefix.len())?;
            (lead.eq_ignore_ascii_case(prefix)
                && rest.as_bytes().first().is_some_and(u8::is_ascii_whitespace))
            .then_some(rest)
        });
    let expression: String = wrapped
        .unwrap_or(question)
        .chars()
        .map(|symbol| match symbol {
            '×' => '*',
            '÷' => '/',
            '−' => '-',
            other => other,
        })
        .collect();
    let mut parser = Parser {
        remaining: &expression,
        operations: 0,
    };
    let value = parser.expression(1, 0)?;
    if parser.peek().is_some() || (wrapped.is_none() && parser.operations == 0) {
        return None;
    }
    let expression = expression
        .split_ascii_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let value = value.render();
    let equation = format!("{expression} = {value}.");
    (equation.len() <= MAX_EQUATION_BYTES).then_some(Calculation { equation, value })
}

struct Parser<'a> {
    remaining: &'a str,
    operations: u8,
}

impl<'a> Parser<'a> {
    fn peek(&mut self) -> Option<u8> {
        self.remaining = self.remaining.trim_ascii_start();
        self.remaining.as_bytes().first().copied()
    }

    fn operation(&mut self) -> Option<()> {
        if self.operations == MAX_OPERATIONS {
            return None;
        }
        self.operations += 1;
        self.remaining = &self.remaining[1..];
        Some(())
    }

    fn expression(&mut self, min_precedence: u8, depth: u8) -> Option<Rational> {
        let mut left = self.atom(depth)?;
        while let Some(operator) = self.peek() {
            let precedence = match operator {
                b'+' | b'-' => 1,
                b'*' | b'/' => 2,
                _ => break,
            };
            if precedence < min_precedence {
                break;
            }
            self.operation()?;
            let right = self.expression(precedence + 1, depth)?;
            left = left.apply(operator, right)?;
        }
        Some(left)
    }

    fn atom(&mut self, depth: u8) -> Option<Rational> {
        if depth > MAX_NESTING {
            return None;
        }
        match self.peek()? {
            sign @ (b'+' | b'-') => {
                self.operation()?;
                let mut value = self.atom(depth + 1)?;
                if sign == b'-' {
                    value.numerator = value.numerator.checked_neg()?;
                }
                Some(value)
            }
            b'(' => {
                self.remaining = &self.remaining[1..];
                let value = self.expression(1, depth + 1)?;
                self.peek().filter(|symbol| *symbol == b')')?;
                self.remaining = &self.remaining[1..];
                Some(value)
            }
            _ => self.number(),
        }
    }

    fn digits(&mut self) -> &'a str {
        let length = self
            .remaining
            .bytes()
            .take_while(u8::is_ascii_digit)
            .count();
        let (digits, rest) = self.remaining.split_at(length);
        self.remaining = rest;
        digits
    }

    fn number(&mut self) -> Option<Rational> {
        let whole = self.digits();
        let Some(rest) = self.remaining.strip_prefix('.') else {
            return Rational::new(whole.parse().ok()?, 1);
        };
        self.remaining = rest;
        let fraction = self.digits();
        let denominator = 10_i128.checked_pow(fraction.len() as u32)?;
        let fraction: i128 = fraction.parse().ok()?;
        let whole: i128 = if whole.is_empty() {
            0
        } else {
            whole.parse().ok()?
        };
        let numerator = whole.checked_mul(denominator)?.checked_add(fraction)?;
        Rational::new(numerator, denominator)
    }
}

struct Rational {
    numerator: i128,
    denominator: i128,
}

impl Rational {
    fn new(numerator: i128, denominator: i128) -> Option<Self> {
        let (numerator, denominator) = match denominator {
            0 => return None,
            value if value < 0 => (numerator.checked_neg()?, denominator.checked_neg()?),
            _ => (numerator, denominator),
        };
        let mut divisor = numerator.unsigned_abs();
        let mut remainder = denominator as u128;
        while remainder != 0 {
            (divisor, remainder) = (remainder, divisor % remainder);
        }
        // The reduced divisor is always positive and no larger than the denominator.
        let divisor = divisor as i128;
        Some(Self {
            numerator: numerator / divisor,
            denominator: denominator / divisor,
        })
    }

    fn apply(self, operator: u8, right: Self) -> Option<Self> {
        let (numerator, denominator) = match operator {
            b'+' | b'-' => {
                let left = self.numerator.checked_mul(right.denominator)?;
                let right_numerator = right.numerator.checked_mul(self.denominator)?;
                let sum = if operator == b'+' {
                    left.checked_add(right_numerator)?
                } else {
                    left.checked_sub(right_numerator)?
                };
                (sum, self.denominator.checked_mul(right.denominator)?)
            }
            b'*' => (
                self.numerator.checked_mul(right.numerator)?,
                self.denominator.checked_mul(right.denominator)?,
            ),
            b'/' => (
                self.numerator.checked_mul(right.denominator)?,
                self.denominator.checked_mul(right.numerator)?,
            ),
            _ => return None,
        };
        Self::new(numerator, denominator)
    }

    fn render(&self) -> String {
        if self.denominator == 1 {
            return self.numerator.to_string();
        }
        let absolute = self.numerator.unsigned_abs();
        let denominator = self.denominator as u128;
        let whole = absolute / denominator;
        let mut remainder = absolute % denominator;
        let mut digits = String::new();
        for _ in 0..MAX_DECIMAL_PLACES {
            let Some(scaled) = remainder.checked_mul(10) else {
                break;
            };
            digits.push(char::from(b'0' + (scaled / denominator) as u8));
            remainder = scaled % denominator;
            if remainder == 0 {
                let sign = if self.numerator < 0 { "-" } else { "" };
                return format!("{sign}{whole}.{digits}");
            }
        }
        format!("{}/{}", self.numerator, self.denominator)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_exact_arithmetic_with_a_complete_equation() {
        let calculation = calculate("what is 5 * 5?").expect("explicit arithmetic");
        assert_eq!(calculation.equation(), "5 * 5 = 25.");
        assert_eq!(calculation.value(), "25");
        for (question, value) in [
            ("2 + 3 * 4", "14"),
            ("10 - 4 - 3", "3"),
            ("12 / 3 / 2", "2"),
            ("Calculate (2 + 3) * -4.", "-20"),
            ("Compute +2 − (-3 × 2)", "8"),
            ("what's 0.1 + .2?", "0.3"),
            ("-1 ÷ 8", "-0.125"),
            ("5 / 15", "1/3"),
            ("2 / (3 / 7)", "14/3"),
            ("evaluate 42", "42"),
        ] {
            assert_eq!(
                calculate(question).as_ref().map(Calculation::value),
                Some(value),
                "{question}"
            );
        }
    }

    #[test]
    fn rejects_partial_parses_and_ordinary_questions() {
        for question in [
            "",
            "42",
            "What is job 5 * 5?",
            "How many jobs finished?",
            "What is the state of job 123?",
            "Calculate 3 / 4 for this CSV",
            "5 * 5 and show my Jobs",
            "5 * 5; 1 / 2",
            "5 / 0",
            "3 +",
            "(2 + 3",
            "1 2 + 3",
            "2(3 + 4)",
            "5^2",
            "what is 127.0.0.1?",
        ] {
            assert!(calculate(question).is_none(), "{question}");
        }
    }

    #[test]
    fn rejects_oversized_inputs_and_checked_overflow() {
        assert!(calculate(&format!("{}1 + 1", " ".repeat(MAX_QUESTION_BYTES))).is_none());
        assert!(calculate(&format!("{} + 1", "0".repeat(MAX_EQUATION_BYTES))).is_none());
        assert!(calculate(&format!(
            "{}1",
            "1+".repeat(usize::from(MAX_OPERATIONS) + 1)
        ))
        .is_none());
        let nested = usize::from(MAX_NESTING) + 1;
        assert!(calculate(&format!(
            "{}1 + 1{}",
            "(".repeat(nested),
            ")".repeat(nested)
        ))
        .is_none());
        assert!(calculate(&format!("{} + 1", i128::MAX)).is_none());
    }

    #[test]
    fn caps_the_normalized_equation() {
        let question = format!("what is 5 {}×   5?", " ".repeat(MAX_EQUATION_BYTES));
        let calculation = calculate(&question).expect("short normalized expression");
        assert_eq!(calculation.equation(), "5 * 5 = 25.");
    }
}
