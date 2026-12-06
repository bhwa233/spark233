/// Converts inline `$...$` / `\(...\)` and block `$$...$$` / `\[...\]` LaTeX formulas inside
/// Markdown text into readable Unicode math, leaving fenced code blocks and unknown commands intact.
pub fn render_markdown_math(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_fence = false;
    for (idx, line) in input.split_inclusive('\n').enumerate() {
        let _ = idx;
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            out.push_str(line);
            continue;
        }
        if in_fence {
            out.push_str(line);
        } else {
            out.push_str(&replace_math_in_text(line));
        }
    }
    out
}

fn replace_math_in_text(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        // Inline code `...` passes through unchanged.
        if bytes[i] == b'`'
            && let Some(rel) = text[i + 1..].find('`')
        {
            let end = i + 1 + rel + 1;
            out.push_str(&text[i..end]);
            i = end;
            continue;
        }
        // Display $$...$$
        if text[i..].starts_with("$$")
            && let Some(rel) = text[i + 2..].find("$$")
        {
            let expr = &text[i + 2..i + 2 + rel];
            let (converted, ok) = convert_tex(expr);
            if ok && !converted.is_empty() {
                out.push_str(&converted);
            } else {
                out.push_str(&text[i..i + 2 + rel + 2]);
            }
            i += 2 + rel + 2;
            continue;
        }
        // Display \[...\]
        if text[i..].starts_with("\\[")
            && let Some(rel) = text[i + 2..].find("\\]")
        {
            let expr = &text[i + 2..i + 2 + rel];
            let (converted, ok) = convert_tex(expr);
            if ok && !converted.is_empty() {
                out.push_str(&converted);
            } else {
                out.push_str(&text[i..i + 2 + rel + 2]);
            }
            i += 2 + rel + 2;
            continue;
        }
        // Inline \(...\)
        if text[i..].starts_with("\\(")
            && let Some(rel) = text[i + 2..].find("\\)")
        {
            let expr = &text[i + 2..i + 2 + rel];
            let (converted, ok) = convert_tex(expr);
            if ok && !converted.is_empty() {
                out.push_str(&converted);
            } else {
                out.push_str(&text[i..i + 2 + rel + 2]);
            }
            i += 2 + rel + 2;
            continue;
        }
        // Inline $...$
        if bytes[i] == b'$'
            && !text[i..].starts_with("$$")
            && let Some(rel) = text[i + 1..].find('$')
            && rel > 0
            && !text[i + 1..i + 1 + rel].contains('\n')
        {
            let expr = &text[i + 1..i + 1 + rel];
            if !expr.starts_with(' ') && !expr.ends_with(' ') {
                let (converted, ok) = convert_tex(expr);
                if ok && !converted.is_empty() {
                    out.push_str(&converted);
                    i += 1 + rel + 1;
                    continue;
                }
            }
        }
        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

pub fn convert_tex(tex: &str) -> (String, bool) {
    let mut parser = Parser {
        chars: tex.chars().collect(),
        pos: 0,
        ok: true,
    };
    let raw = parser.sequence(false);
    (tidy(&raw), parser.ok)
}

fn tidy(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last_space = false;
    for ch in s.chars() {
        if ch == ' ' {
            if !last_space && !out.is_empty() {
                out.push(' ');
            }
            last_space = true;
        } else {
            out.push(ch);
            last_space = false;
        }
    }
    out.trim().to_owned()
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
    ok: bool,
}

impl Parser {
    fn sequence(&mut self, stop_at_brace: bool) -> String {
        let mut out = String::new();
        while self.pos < self.chars.len() {
            let ch = self.chars[self.pos];
            if ch == '}' {
                self.pos += 1;
                if stop_at_brace {
                    return out;
                }
                continue;
            }
            if ch == '^' || ch == '_' {
                self.pos += 1;
                let arg = self.argument();
                out.push_str(&script(&arg, ch == '^'));
                continue;
            }
            if ch == '{' {
                self.pos += 1;
                out.push_str(&self.sequence(true));
                continue;
            }
            if ch == '\\' {
                out.push_str(&self.command());
                continue;
            }
            if ch == '~' {
                out.push(' ');
                self.pos += 1;
                continue;
            }
            if ch == '&' {
                out.push_str("  ");
                self.pos += 1;
                continue;
            }
            if ch.is_whitespace() {
                out.push(' ');
                self.pos += 1;
                continue;
            }
            if (ch == '+' || ch == '-') && is_unary(&out) {
                out.push(if ch == '-' { '−' } else { '+' });
            } else if let Some(op) = operator(ch) {
                out.push_str(op);
            } else {
                out.push(ch);
            }
            self.pos += 1;
        }
        out
    }

    fn argument(&mut self) -> String {
        while self.pos < self.chars.len() && self.chars[self.pos] == ' ' {
            self.pos += 1;
        }
        if self.pos >= self.chars.len() {
            return String::new();
        }
        if self.chars[self.pos] == '{' {
            self.pos += 1;
            return self.sequence(true).trim().to_owned();
        }
        if self.chars[self.pos] == '\\' {
            return self.command().trim().to_owned();
        }
        let ch = self.chars[self.pos];
        self.pos += 1;
        ch.to_string()
    }

    fn optional_argument(&mut self) -> Option<String> {
        while self.pos < self.chars.len() && self.chars[self.pos] == ' ' {
            self.pos += 1;
        }
        if self.pos >= self.chars.len() || self.chars[self.pos] != '[' {
            return None;
        }
        let start = self.pos + 1;
        let rel_end = self.chars[start..].iter().position(|&c| c == ']')?;
        let inner: String = self.chars[start..start + rel_end].iter().collect();
        self.pos = start + rel_end + 1;
        let (converted, ok) = convert_tex(&inner);
        if !ok {
            self.ok = false;
        }
        Some(converted)
    }

    fn command(&mut self) -> String {
        self.pos += 1;
        if self.pos >= self.chars.len() {
            return String::new();
        }
        let first = self.chars[self.pos];
        if !first.is_ascii_alphabetic() {
            self.pos += 1;
            return match first {
                ',' | ':' | ';' | ' ' => " ".to_owned(),
                '!' => String::new(),
                '\\' => "  ".to_owned(),
                '|' => "‖".to_owned(),
                other => other.to_string(),
            };
        }
        let start = self.pos;
        while self.pos < self.chars.len() && self.chars[self.pos].is_ascii_alphabetic() {
            self.pos += 1;
        }
        let name: String = self.chars[start..self.pos].iter().collect();
        if let Some(sym) = symbol(&name) {
            return sym.to_owned();
        }
        if matches!(
            name.as_str(),
            "sin"
                | "cos"
                | "tan"
                | "cot"
                | "sec"
                | "csc"
                | "arcsin"
                | "arccos"
                | "arctan"
                | "sinh"
                | "cosh"
                | "tanh"
                | "log"
                | "ln"
                | "exp"
                | "lim"
                | "max"
                | "min"
                | "sup"
                | "inf"
                | "det"
                | "dim"
                | "gcd"
                | "arg"
                | "deg"
                | "mod"
        ) {
            return format!("{name} ");
        }
        match name.as_str() {
            "frac" | "dfrac" | "tfrac" | "cfrac" => {
                let a = self.argument();
                let b = self.argument();
                format!("({a})/({b})")
            }
            "sqrt" => {
                let opt = self.optional_argument();
                let body = self.argument();
                match opt {
                    Some(n) => format!("{}√({body})", script(&n, true)),
                    None => format!("√({body})"),
                }
            }
            "text" | "mathrm" | "mathbf" | "mathit" | "mathsf" | "mathtt" | "operatorname" => {
                self.argument()
            }
            "mathbb" => self
                .argument()
                .chars()
                .map(|c| match c {
                    'R' => 'ℝ',
                    'N' => 'ℕ',
                    'Z' => 'ℤ',
                    'Q' => 'ℚ',
                    'C' => 'ℂ',
                    'P' => 'ℙ',
                    'E' => '𝔼',
                    other => other,
                })
                .collect(),
            "vec" | "hat" | "bar" | "dot" | "tilde" | "overline" => {
                let combining = match name.as_str() {
                    "vec" => '\u{20D7}',
                    "hat" => '\u{0302}',
                    "bar" | "overline" => '\u{0304}',
                    "dot" => '\u{0307}',
                    _ => '\u{0303}',
                };
                let arg = self.argument();
                if arg.chars().count() == 1 {
                    format!("{arg}{combining}")
                } else {
                    arg
                }
            }
            "left" | "right" | "big" | "Big" | "bigg" | "Bigg" | "displaystyle" | "textstyle" => {
                String::new()
            }
            "quad" => "  ".to_owned(),
            "qquad" => "    ".to_owned(),
            "begin" | "end" => {
                self.ok = false;
                format!("\\{name}")
            }
            _ => {
                self.ok = false;
                format!("\\{name}")
            }
        }
    }
}

fn is_unary(out: &str) -> bool {
    let trimmed = out.trim_end();
    trimmed.is_empty()
        || trimmed
            .chars()
            .last()
            .is_some_and(|c| "([{=<>+−±∓×·÷,≤≥≠≈^_|".contains(c))
}

fn operator(ch: char) -> Option<&'static str> {
    Some(match ch {
        '=' => " = ",
        '<' => " < ",
        '>' => " > ",
        '+' => " + ",
        '-' => " − ",
        '*' => " ∗ ",
        _ => return None,
    })
}

fn script(text: &str, super_script: bool) -> String {
    let mapped: Option<String> = text
        .chars()
        .map(|c| {
            if super_script {
                match c {
                    '0' => Some('⁰'),
                    '1' => Some('¹'),
                    '2' => Some('²'),
                    '3' => Some('³'),
                    '4' => Some('⁴'),
                    '5' => Some('⁵'),
                    '6' => Some('⁶'),
                    '7' => Some('⁷'),
                    '8' => Some('⁸'),
                    '9' => Some('⁹'),
                    '+' => Some('⁺'),
                    '-' | '−' => Some('⁻'),
                    '=' => Some('⁼'),
                    '(' => Some('⁽'),
                    ')' => Some('⁾'),
                    'n' => Some('ⁿ'),
                    'i' => Some('ⁱ'),
                    _ => None,
                }
            } else {
                match c {
                    '0' => Some('₀'),
                    '1' => Some('₁'),
                    '2' => Some('₂'),
                    '3' => Some('₃'),
                    '4' => Some('₄'),
                    '5' => Some('₅'),
                    '6' => Some('₆'),
                    '7' => Some('₇'),
                    '8' => Some('₈'),
                    '9' => Some('₉'),
                    '+' => Some('₊'),
                    '-' | '−' => Some('₋'),
                    '=' => Some('₌'),
                    '(' => Some('₍'),
                    ')' => Some('₎'),
                    'a' => Some('ₐ'),
                    'e' => Some('ₑ'),
                    'i' => Some('ᵢ'),
                    'j' => Some('ⱼ'),
                    'k' => Some('ₖ'),
                    'n' => Some('ₙ'),
                    'x' => Some('ₓ'),
                    _ => None,
                }
            }
        })
        .collect();
    if let Some(mapped) = mapped {
        mapped
    } else if super_script {
        format!("^({text})")
    } else {
        format!("_({text})")
    }
}

fn symbol(name: &str) -> Option<&'static str> {
    Some(match name {
        "alpha" => "α",
        "beta" => "β",
        "gamma" => "γ",
        "delta" => "δ",
        "epsilon" | "varepsilon" => "ε",
        "zeta" => "ζ",
        "eta" => "η",
        "theta" | "vartheta" => "θ",
        "iota" => "ι",
        "kappa" => "κ",
        "lambda" => "λ",
        "mu" => "μ",
        "nu" => "ν",
        "xi" => "ξ",
        "pi" => "π",
        "rho" => "ρ",
        "sigma" => "σ",
        "tau" => "τ",
        "upsilon" => "υ",
        "phi" | "varphi" => "φ",
        "chi" => "χ",
        "psi" => "ψ",
        "omega" => "ω",
        "Gamma" => "Γ",
        "Delta" => "Δ",
        "Theta" => "Θ",
        "Lambda" => "Λ",
        "Xi" => "Ξ",
        "Pi" => "Π",
        "Sigma" => "Σ",
        "Phi" => "Φ",
        "Psi" => "Ψ",
        "Omega" => "Ω",
        "pm" => " ± ",
        "mp" => " ∓ ",
        "times" => " × ",
        "cdot" => " · ",
        "div" => " ÷ ",
        "le" | "leq" => " ≤ ",
        "ge" | "geq" => " ≥ ",
        "ne" | "neq" => " ≠ ",
        "approx" => " ≈ ",
        "equiv" => " ≡ ",
        "propto" => " ∝ ",
        "infty" => "∞",
        "partial" => "∂",
        "nabla" => "∇",
        "sum" => "∑",
        "prod" => "∏",
        "int" => "∫",
        "in" => " ∈ ",
        "notin" => " ∉ ",
        "subset" => " ⊂ ",
        "subseteq" => " ⊆ ",
        "cup" => " ∪ ",
        "cap" => " ∩ ",
        "emptyset" | "varnothing" => "∅",
        "forall" => "∀",
        "exists" => "∃",
        "to" | "rightarrow" => " → ",
        "leftarrow" => " ← ",
        "Rightarrow" => " ⇒ ",
        "Leftrightarrow" => " ⇔ ",
        "dots" | "ldots" => "…",
        "cdots" => "⋯",
        "degree" => "°",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_inline_and_display_formulas_while_preserving_code_blocks() {
        let md = "Euler: $e^{i\\pi} + 1 = 0$ and $$\\frac{\\alpha}{\\sqrt{2}}$$\n```sh\necho $HOME\n```\n";
        let rendered = render_markdown_math(md);
        assert!(rendered.contains("e^(iπ) + 1 = 0"));
        assert!(rendered.contains("(α)/(√(2))"));
        assert!(rendered.contains("echo $HOME"));
    }
}
