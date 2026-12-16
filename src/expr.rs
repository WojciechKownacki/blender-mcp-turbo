//! Arithmetic formulas such as `0.2*sin(4*x) + fbm(x, y, 5)`, compiled once and then
//! evaluated for every point of a surface.

use std::collections::HashMap;

#[derive(Clone, Copy)]
enum Op {
    Push(f64),
    Load(usize),
    Negate,
    Binary(fn(f64, f64) -> f64),
    Call(Function),
}

#[derive(Clone, Copy)]
enum Function {
    One(fn(f64) -> f64),
    Two(fn(f64, f64) -> f64),
    Three(fn(f64, f64, f64) -> f64),
}

pub struct Formula {
    ops: Vec<Op>,
    depth: usize,
}

/// How deep parentheses and unary signs may nest; the parser is recursive.
const MAX_NESTING: usize = 64;

fn function(name: &str) -> Option<Function> {
    use Function::{One, Three, Two};
    Some(match name {
        "sin" => One(f64::sin),
        "cos" => One(f64::cos),
        "tan" => One(f64::tan),
        "asin" => One(f64::asin),
        "acos" => One(f64::acos),
        "atan" => One(f64::atan),
        "sinh" => One(f64::sinh),
        "cosh" => One(f64::cosh),
        "tanh" => One(f64::tanh),
        "sqrt" => One(f64::sqrt),
        "abs" => One(f64::abs),
        "exp" => One(f64::exp),
        "log" => One(f64::ln),
        "floor" => One(f64::floor),
        "ceil" => One(f64::ceil),
        "round" => One(f64::round),
        "fract" => One(|x| x - x.floor()),
        "sign" => One(|x| if x == 0.0 { 0.0 } else { x.signum() }),
        "atan2" => Two(f64::atan2),
        "hypot" => Two(f64::hypot),
        "min" => Two(f64::min),
        "max" => Two(f64::max),
        "pow" => Two(f64::powf),
        "mod" => Two(f64::rem_euclid),
        "step" => Two(|edge, x| f64::from(x >= edge)),
        "noise" => Two(noise),
        "clamp" => Three(|x, low, high| x.max(low).min(high)),
        "mix" => Three(|a, b, t| a + (b - a) * t),
        "smoothstep" => Three(|low, high, x| {
            let t = ((x - low) / (high - low)).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        }),
        "fbm" => Three(|x, y, octaves| layered(x, y, octaves, |n| n)),
        "ridged" => Three(|x, y, octaves| layered(x, y, octaves, |n| 1.0 - 2.0 * n.abs())),
        _ => return None,
    })
}

/// Names for error messages.
const FUNCTIONS: &str = "sin cos tan asin acos atan sinh cosh tanh sqrt abs exp log floor ceil \
round fract sign; atan2 hypot min max pow mod step noise(x,y); clamp(x,lo,hi) mix(a,b,t) \
smoothstep(lo,hi,x) fbm(x,y,octaves) ridged(x,y,octaves)";

/// Gradient noise in about -1..1 with one feature per unit.
fn noise(x: f64, y: f64) -> f64 {
    let (cell_x, cell_y) = (x.floor(), y.floor());
    let (fx, fy) = (x - cell_x, y - cell_y);
    let corner = |dx: f64, dy: f64| {
        let mut hash = ((cell_x + dx) as i64 as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
            ^ ((cell_y + dy) as i64 as u64).wrapping_mul(0xc2b2_ae3d_27d4_eb4f);
        hash = (hash ^ hash >> 29).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        hash ^= hash >> 32;
        let angle = (hash & 0xffff) as f64 * (std::f64::consts::TAU / 65536.0);
        angle.cos() * (fx - dx) + angle.sin() * (fy - dy)
    };
    let fade = |t: f64| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    let (u, v) = (fade(fx), fade(fy));
    let low = corner(0.0, 0.0) * (1.0 - u) + corner(1.0, 0.0) * u;
    let high = corner(0.0, 1.0) * (1.0 - u) + corner(1.0, 1.0) * u;
    (low * (1.0 - v) + high * v) * std::f64::consts::SQRT_2
}

fn layered(x: f64, y: f64, octaves: f64, shape: fn(f64) -> f64) -> f64 {
    let (mut sum, mut scale, mut strength) = (0.0, 1.0, 0.5);
    for octave in 0..octaves.clamp(1.0, 12.0) as u32 {
        // The offset keeps the octaves from sharing their zero points.
        let shift = f64::from(octave) * 17.31;
        sum += shape(noise(x * scale + shift, y * scale - shift)) * strength;
        scale *= 2.0;
        strength *= 0.5;
    }
    sum
}

struct Parser<'a> {
    text: &'a str,
    at: usize,
    variables: &'a [&'a str],
    constants: &'a HashMap<String, f64>,
    ops: Vec<Op>,
    nesting: usize,
}

impl Parser<'_> {
    fn fail<T>(&self, problem: &str) -> Result<T, String> {
        Err(format!(
            "{problem} at position {} of {:?}",
            self.at + 1,
            self.text
        ))
    }

    fn peek(&mut self) -> Option<u8> {
        let rest = &self.text.as_bytes()[self.at..];
        self.at += rest
            .iter()
            .take_while(|byte| byte.is_ascii_whitespace())
            .count();
        self.text.as_bytes().get(self.at).copied()
    }

    fn accept(&mut self, symbol: &str) -> bool {
        self.peek();
        let found = self.text[self.at..].starts_with(symbol);
        if found {
            self.at += symbol.len();
        }
        found
    }

    /// Operators from the loosest to the tightest: comparison, sum, product.
    fn binary(&mut self, level: usize) -> Result<(), String> {
        type Operator = (&'static str, fn(f64, f64) -> f64);
        const LEVELS: [&[Operator]; 3] = [
            &[
                ("<=", |a, b| f64::from(a <= b)),
                (">=", |a, b| f64::from(a >= b)),
                ("<", |a, b| f64::from(a < b)),
                (">", |a, b| f64::from(a > b)),
            ],
            &[("+", |a, b| a + b), ("-", |a, b| a - b)],
            &[
                ("*", |a, b| a * b),
                ("/", |a, b| a / b),
                ("%", f64::rem_euclid),
            ],
        ];
        let Some(choices) = LEVELS.get(level) else {
            return self.unary();
        };
        self.binary(level + 1)?;
        while let Some((_, apply)) = choices.iter().find(|(symbol, _)| {
            // `**` belongs to the power operator, which `unary` has already dealt with
            self.accept(symbol)
        }) {
            self.binary(level + 1)?;
            self.ops.push(Op::Binary(*apply));
        }
        Ok(())
    }

    fn unary(&mut self) -> Result<(), String> {
        self.nesting += 1;
        if self.nesting > MAX_NESTING {
            return self.fail("too deeply nested");
        }
        if self.accept("-") {
            self.unary()?;
            self.ops.push(Op::Negate);
        } else if self.accept("+") {
            self.unary()?;
        } else {
            self.atom()?;
            if self.accept("^") || self.accept("**") {
                self.unary()?;
                self.ops.push(Op::Binary(f64::powf));
            }
        }
        self.nesting -= 1;
        Ok(())
    }

    fn atom(&mut self) -> Result<(), String> {
        match self.peek() {
            Some(b'(') => {
                self.at += 1;
                self.binary(0)?;
                if !self.accept(")") {
                    return self.fail("missing )");
                }
                Ok(())
            }
            Some(b'0'..=b'9' | b'.') => self.number(),
            Some(byte) if byte.is_ascii_alphabetic() || byte == b'_' => self.name(),
            _ => self.fail("expected a number, a name or ("),
        }
    }

    fn number(&mut self) -> Result<(), String> {
        let bytes = self.text.as_bytes();
        let mut end = self.at;
        while let Some(byte) = bytes.get(end) {
            let exponent_sign =
                matches!(byte, b'+' | b'-') && matches!(bytes[end - 1], b'e' | b'E');
            if !(byte.is_ascii_digit() || matches!(byte, b'.' | b'e' | b'E') || exponent_sign) {
                break;
            }
            end += 1;
        }
        let Ok(value) = self.text[self.at..end].parse() else {
            return self.fail("unreadable number");
        };
        self.at = end;
        self.ops.push(Op::Push(value));
        Ok(())
    }

    fn name(&mut self) -> Result<(), String> {
        let rest = &self.text[self.at..];
        let length = rest
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .unwrap_or(rest.len());
        let name = &rest[..length];
        if let Some(function) = function(name) {
            self.at += length;
            return self.arguments(name, function);
        }
        let op = if let Some(index) = self.variables.iter().position(|variable| *variable == name) {
            Op::Load(index)
        } else if let Some(value) = self.constants.get(name) {
            Op::Push(*value)
        } else {
            match name {
                "pi" => Op::Push(std::f64::consts::PI),
                "tau" => Op::Push(std::f64::consts::TAU),
                "e" => Op::Push(std::f64::consts::E),
                _ => {
                    let variables = self.variables.join(", ");
                    return self.fail(&format!(
                        "unknown name {name:?} (variables: {variables}; functions: {FUNCTIONS})"
                    ));
                }
            }
        };
        self.at += length;
        self.ops.push(op);
        Ok(())
    }

    fn arguments(&mut self, name: &str, function: Function) -> Result<(), String> {
        let wanted = match function {
            Function::One(_) => 1,
            Function::Two(_) => 2,
            Function::Three(_) => 3,
        };
        if !self.accept("(") {
            return self.fail(&format!("{name} needs ("));
        }
        for index in 0..wanted {
            if index > 0 && !self.accept(",") {
                return self.fail(&format!("{name} takes {wanted} values"));
            }
            self.binary(0)?;
        }
        if !self.accept(")") {
            return self.fail(&format!("{name} takes {wanted} values"));
        }
        self.ops.push(Op::Call(function));
        Ok(())
    }
}

impl Formula {
    /// `variables` are given per point, `constants` are folded in.
    pub fn parse(
        text: &str,
        variables: &[&str],
        constants: &HashMap<String, f64>,
    ) -> Result<Formula, String> {
        let mut parser = Parser {
            text,
            at: 0,
            variables,
            constants,
            ops: Vec::new(),
            nesting: 0,
        };
        parser.binary(0)?;
        if parser.peek().is_some() {
            return parser.fail("unexpected text");
        }
        let (mut depth, mut deepest) = (0usize, 0usize);
        for op in &parser.ops {
            match op {
                Op::Push(_) | Op::Load(_) => depth += 1,
                Op::Binary(_) | Op::Call(Function::Two(_)) => depth -= 1,
                Op::Call(Function::Three(_)) => depth -= 2,
                Op::Negate | Op::Call(Function::One(_)) => {}
            }
            deepest = deepest.max(depth);
        }
        Ok(Formula {
            ops: parser.ops,
            depth: deepest,
        })
    }

    /// A stack to pass to `eval`; reuse it between points.
    pub fn stack(&self) -> Vec<f64> {
        vec![0.0; self.depth]
    }

    pub fn eval(&self, variables: &[f64], stack: &mut [f64]) -> f64 {
        let mut top = 0;
        for op in &self.ops {
            match *op {
                Op::Push(value) => {
                    stack[top] = value;
                    top += 1;
                }
                Op::Load(index) => {
                    stack[top] = variables[index];
                    top += 1;
                }
                Op::Negate => stack[top - 1] = -stack[top - 1],
                Op::Call(Function::One(apply)) => stack[top - 1] = apply(stack[top - 1]),
                Op::Binary(apply) | Op::Call(Function::Two(apply)) => {
                    top -= 1;
                    stack[top - 1] = apply(stack[top - 1], stack[top]);
                }
                Op::Call(Function::Three(apply)) => {
                    top -= 2;
                    stack[top - 1] = apply(stack[top - 1], stack[top], stack[top + 1]);
                }
            }
        }
        stack[0]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(text: &str) -> f64 {
        let constants = HashMap::from([("k".to_owned(), 3.0)]);
        let formula = Formula::parse(text, &["x", "y"], &constants).unwrap();
        formula.eval(&[2.0, 5.0], &mut formula.stack())
    }

    fn problem(text: &str) -> String {
        Formula::parse(text, &["x", "y"], &HashMap::new())
            .err()
            .unwrap()
    }

    #[test]
    fn follows_the_usual_precedence() {
        assert_eq!(value("1 + 2 * 3"), 7.0);
        assert_eq!(value("(1 + 2) * 3"), 9.0);
        assert_eq!(value("2 ^ 3 ^ 2"), 512.0);
        assert_eq!(value("2 ** 3 * 2"), 16.0);
        assert_eq!(value("-x ^ 2"), -4.0);
        assert_eq!(value("2 ^ -1"), 0.5);
        assert_eq!(value("10 - 4 - 3"), 3.0);
        assert_eq!(value("y % 3"), 2.0);
        assert_eq!(value("1.5e2 + 1e-1"), 150.1);
        assert_eq!(value("(x < y) * k"), 3.0);
        assert_eq!(value("x >= 2"), 1.0);
    }

    #[test]
    fn knows_functions_and_constants() {
        assert!((value("sin(pi / 2) + cos(0)") - 2.0).abs() < 1e-12);
        assert_eq!(value("max(x, y) - min(x, y)"), 3.0);
        assert_eq!(value("clamp(7, 0, x)"), 2.0);
        assert_eq!(value("mix(0, 10, 0.25)"), 2.5);
        assert_eq!(value("smoothstep(0, 1, 0.5)"), 0.5);
    }

    #[test]
    fn explains_mistakes() {
        assert!(problem("z + 1").contains("unknown name \"z\""));
        assert!(problem("(1 + 2").contains("missing )"));
        assert!(problem("sin(1, 2)").contains("takes 1 values"));
        assert!(problem("1 2").contains("unexpected text"));
        assert!(problem("").contains("expected a number"));
        assert!(problem(&"(".repeat(5000)).contains("nested"));
        assert!(problem("ż").contains("expected a number"));
    }

    #[test]
    fn noise_is_smooth_bounded_and_repeatable() {
        let mut highest = 0.0f64;
        for i in 0..20_000 {
            let (x, y) = (f64::from(i) * 0.137 - 900.0, f64::from(i) * 0.071);
            let here = noise(x, y);
            assert_eq!(here, noise(x, y));
            assert!((here - noise(x + 1e-6, y)).abs() < 1e-4);
            highest = highest.max(here.abs());
        }
        assert!(highest > 0.5 && highest <= 1.0, "{highest}");
    }
}
