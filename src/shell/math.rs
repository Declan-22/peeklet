//! Native LaTeX / KaTeX-compatible math parser and GPUI renderer for
//! Markdown inline (`$...$`) and display (`$$...$$`) equations.

use gpui::{AnyElement, FontStyle, FontWeight, ImageSource, ObjectFit, div, img, prelude::*, px, rgba};

use crate::theme::{FONT_SERIF, Theme, WEIGHT_MEDIUM};

/// Parsed LaTeX math AST node.
#[derive(Clone, Debug, PartialEq)]
pub enum MathNode {
    /// Italic math identifier (variable, e.g. `x`, `U`, `F`).
    Ident(String),
    /// Upright number literal (e.g. `1`, `2`, `3.14`).
    Number(String),
    /// Upright roman text (`\mathrm{d}`, `\text{area}`, `\sin`, `\cos`, etc.).
    Text(String),
    /// Emphasized/vector math (`\mathbf{F}`, `\boldsymbol{v}`) using `WEIGHT_MEDIUM`.
    Bold(Vec<MathNode>),
    /// Binary or relational operator with symmetric horizontal spacing (`=`, `+`, `−`, `∴`).
    Op(String),
    /// Upright or Greek symbol (`Δ`, `π`, `α`, `∞`, `∂`, `∇`).
    Symbol(String),
    /// Large calculus/series operator (`∫`, `∑`, `∏`, `∮`).
    BigOp(String),
    /// Punctuation or delimiter (`(`, `)`, `[`, `]`, `|`, `,`).
    Punct(String),
    /// Explicit horizontal spacing in `em` fractions (`\,`, `\;`, `\quad`, `\qquad`).
    Space(f32),
    /// Stacked fraction `\frac{num}{den}`.
    Frac {
        num: Vec<MathNode>,
        den: Vec<MathNode>,
    },
    /// Radical `\sqrt{body}` or `\sqrt[index]{body}`.
    Sqrt {
        index: Option<Vec<MathNode>>,
        body: Vec<MathNode>,
    },
    /// Overbar `\overline{...}` or `\bar{...}`.
    Overline(Vec<MathNode>),
    /// Base with superscript and/or subscript (`x^2`, `v_0`, `x_i^2`, `\int_a^b`).
    Script {
        base: Box<MathNode>,
        sup: Option<Vec<MathNode>>,
        sub: Option<Vec<MathNode>>,
    },
    /// Grouped sub-expression `{...}`.
    Group(Vec<MathNode>),
}

/// If `line` (trimmed) is a single-line display math block `$$...$$`, return
/// the inner LaTeX expression.
pub fn parse_display_math_line(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    if trimmed.len() >= 4 && trimmed.starts_with("$$") && trimmed.ends_with("$$") {
        let inner = trimmed[2..trimmed.len() - 2].trim();
        if !inner.is_empty() {
            return Some(inner);
        }
    }
    None
}

/// Parse a LaTeX math expression into a sequence of `MathNode`s.
pub fn parse_latex_math(src: &str) -> Vec<MathNode> {
    let mut parser = Parser {
        src,
        bytes: src.as_bytes(),
        pos: 0,
    };
    parser.parse_seq(false)
}

struct Parser<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn parse_seq(&mut self, stop_at_brace: bool) -> Vec<MathNode> {
        let mut nodes = Vec::new();
        loop {
            self.skip_ws();
            let Some(b) = self.peek() else {
                break;
            };
            if stop_at_brace && b == b'}' {
                self.pos += 1;
                break;
            }
            if let Some(node) = self.parse_item() {
                nodes.push(node);
            }
        }
        nodes
    }

    fn parse_item(&mut self) -> Option<MathNode> {
        let base = self.parse_atom()?;
        let mut sup: Option<Vec<MathNode>> = None;
        let mut sub: Option<Vec<MathNode>> = None;
        loop {
            self.skip_ws();
            match self.peek() {
                Some(b'^') => {
                    self.pos += 1;
                    sup = Some(self.parse_arg());
                }
                Some(b'_') => {
                    self.pos += 1;
                    sub = Some(self.parse_arg());
                }
                _ => break,
            }
        }
        if sup.is_some() || sub.is_some() {
            Some(MathNode::Script {
                base: Box::new(base),
                sup,
                sub,
            })
        } else {
            Some(base)
        }
    }

    /// Parse a single mandatory LaTeX argument: either `{...}` or a single atom.
    fn parse_arg(&mut self) -> Vec<MathNode> {
        self.skip_ws();
        if self.peek() == Some(b'{') {
            self.pos += 1;
            self.parse_seq(true)
        } else if let Some(atom) = self.parse_atom() {
            vec![atom]
        } else {
            Vec::new()
        }
    }

    /// Parse raw text inside `\text{...}` or `\mathrm{...}` preserving spaces.
    fn parse_raw_group(&mut self) -> String {
        self.skip_ws();
        if self.peek() == Some(b'{') {
            self.pos += 1;
            let start = self.pos;
            let mut depth = 1usize;
            while self.pos < self.bytes.len() && depth > 0 {
                match self.bytes[self.pos] {
                    b'{' => depth += 1,
                    b'}' => depth -= 1,
                    _ => {}
                }
                self.pos += 1;
            }
            let end = if depth == 0 {
                self.pos.saturating_sub(1)
            } else {
                self.pos
            };
            self.src[start..end].to_string()
        } else if let Some(ch) = self.src[self.pos..].chars().next() {
            self.pos += ch.len_utf8();
            ch.to_string()
        } else {
            String::new()
        }
    }

    fn parse_atom(&mut self) -> Option<MathNode> {
        self.skip_ws();
        let b = self.peek()?;
        match b {
            b'{' => {
                self.pos += 1;
                let inner = self.parse_seq(true);
                Some(MathNode::Group(inner))
            }
            b'}' => {
                self.pos += 1;
                None
            }
            b'\\' => self.parse_command(),
            b'0'..=b'9' => {
                let start = self.pos;
                while self.pos < self.bytes.len()
                    && (self.bytes[self.pos].is_ascii_digit() || self.bytes[self.pos] == b'.')
                {
                    self.pos += 1;
                }
                Some(MathNode::Number(self.src[start..self.pos].to_string()))
            }
            b'a'..=b'z' | b'A'..=b'Z' => {
                let ch = self.src[self.pos..].chars().next()?;
                self.pos += ch.len_utf8();
                Some(MathNode::Ident(ch.to_string()))
            }
            b'-' => {
                self.pos += 1;
                Some(MathNode::Op("−".into()))
            }
            b'+' | b'=' | b'<' | b'>' => {
                self.pos += 1;
                Some(MathNode::Op((b as char).to_string()))
            }
            b'*' => {
                self.pos += 1;
                Some(MathNode::Op("·".into()))
            }
            b'/' => {
                self.pos += 1;
                Some(MathNode::Punct("/".into()))
            }
            b'(' | b')' | b'[' | b']' | b'|' | b',' | b';' | b':' | b'!' | b'\'' => {
                self.pos += 1;
                Some(MathNode::Punct((b as char).to_string()))
            }
            _ => {
                let ch = self.src[self.pos..].chars().next()?;
                self.pos += ch.len_utf8();
                Some(MathNode::Symbol(ch.to_string()))
            }
        }
    }

    fn parse_command(&mut self) -> Option<MathNode> {
        self.pos += 1; // skip '\\'
        if self.pos >= self.bytes.len() {
            return None;
        }
        let first = self.bytes[self.pos];
        if !first.is_ascii_alphabetic() {
            self.pos += 1;
            return match first {
                b',' => Some(MathNode::Space(0.18)),
                b':' | b'>' => Some(MathNode::Space(0.24)),
                b';' => Some(MathNode::Space(0.30)),
                b'!' => None,
                b' ' => Some(MathNode::Space(0.30)),
                b'{' | b'}' | b'|' | b'%' | b'$' | b'&' | b'#' | b'_' => {
                    Some(MathNode::Punct((first as char).to_string()))
                }
                b'\\' => Some(MathNode::Space(0.40)),
                _ => Some(MathNode::Symbol((first as char).to_string())),
            };
        }

        let start = self.pos;
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_alphabetic() {
            self.pos += 1;
        }
        let cmd = &self.src[start..self.pos];

        match cmd {
            "frac" | "dfrac" | "tfrac" | "cfrac" => {
                let num = self.parse_arg();
                let den = self.parse_arg();
                Some(MathNode::Frac { num, den })
            }
            "sqrt" => {
                self.skip_ws();
                let index = if self.peek() == Some(b'[') {
                    self.pos += 1;
                    let idx_start = self.pos;
                    while self.pos < self.bytes.len() && self.bytes[self.pos] != b']' {
                        self.pos += 1;
                    }
                    let idx_src = &self.src[idx_start..self.pos];
                    if self.peek() == Some(b']') {
                        self.pos += 1;
                    }
                    Some(parse_latex_math(idx_src))
                } else {
                    None
                };
                let body = self.parse_arg();
                Some(MathNode::Sqrt { index, body })
            }
            "mathrm" | "text" | "textrm" | "operatorname" | "rm" => {
                let raw = self.parse_raw_group();
                Some(MathNode::Text(raw))
            }
            "mathbf" | "boldsymbol" | "bf" => Some(MathNode::Bold(self.parse_arg())),
            "mathit" | "it" => Some(MathNode::Group(self.parse_arg())),
            "overline" => Some(MathNode::Overline(self.parse_arg())),
            "bar" => {
                let inner = self.parse_raw_group();
                Some(MathNode::Symbol(format!("{inner}\u{0304}")))
            }
            "vec" => {
                let inner = self.parse_raw_group();
                Some(MathNode::Ident(format!("{inner}\u{20D7}")))
            }
            "hat" => {
                let inner = self.parse_raw_group();
                Some(MathNode::Ident(format!("{inner}\u{0302}")))
            }
            "dot" => {
                let inner = self.parse_raw_group();
                Some(MathNode::Ident(format!("{inner}\u{0307}")))
            }
            "ddot" => {
                let inner = self.parse_raw_group();
                Some(MathNode::Ident(format!("{inner}\u{0308}")))
            }
            "tilde" => {
                let inner = self.parse_raw_group();
                Some(MathNode::Ident(format!("{inner}\u{0303}")))
            }
            "left" | "right" | "big" | "Big" | "bigg" | "Bigg" => {
                self.skip_ws();
                if self.peek() == Some(b'.') {
                    self.pos += 1;
                    None
                } else {
                    self.parse_atom()
                }
            }
            "quad" => Some(MathNode::Space(0.8)),
            "qquad" => Some(MathNode::Space(1.4)),
            "thinspace" => Some(MathNode::Space(0.18)),
            "limits" | "nolimits" | "displaystyle" | "textstyle" => None,
            // Big operators
            "int" => Some(MathNode::BigOp("∫".into())),
            "iint" => Some(MathNode::BigOp("∬".into())),
            "iiint" => Some(MathNode::BigOp("∭".into())),
            "oint" => Some(MathNode::BigOp("∮".into())),
            "sum" => Some(MathNode::BigOp("∑".into())),
            "prod" => Some(MathNode::BigOp("∏".into())),
            // Named upright functions
            "sin" | "cos" | "tan" | "cot" | "sec" | "csc" | "arcsin" | "arccos" | "arctan"
            | "sinh" | "cosh" | "tanh" | "ln" | "log" | "exp" | "lim" | "max" | "min" | "sup"
            | "inf" | "det" | "gcd" | "deg" | "mod" => Some(MathNode::Text(cmd.to_string())),
            _ => {
                if let Some((sym, is_op)) = lookup_latex_symbol(cmd) {
                    if is_op {
                        Some(MathNode::Op(sym.into()))
                    } else {
                        Some(MathNode::Symbol(sym.into()))
                    }
                } else {
                    // Fallback: render unknown command name as upright text so nothing disappears.
                    Some(MathNode::Text(cmd.to_string()))
                }
            }
        }
    }
}

/// Returns `(unicode_symbol, is_operator_with_spacing)`.
fn lookup_latex_symbol(cmd: &str) -> Option<(&'static str, bool)> {
    Some(match cmd {
        // Greek lowercase
        "alpha" => ("α", false),
        "beta" => ("β", false),
        "gamma" => ("γ", false),
        "delta" => ("δ", false),
        "epsilon" | "varepsilon" => ("ε", false),
        "zeta" => ("ζ", false),
        "eta" => ("η", false),
        "theta" | "vartheta" => ("θ", false),
        "iota" => ("ι", false),
        "kappa" => ("κ", false),
        "lambda" => ("λ", false),
        "mu" => ("μ", false),
        "nu" => ("ν", false),
        "xi" => ("ξ", false),
        "pi" | "varpi" => ("π", false),
        "rho" | "varrho" => ("ρ", false),
        "sigma" | "varsigma" => ("σ", false),
        "tau" => ("τ", false),
        "upsilon" => ("υ", false),
        "phi" => ("φ", false),
        "varphi" => ("φ", false),
        "chi" => ("χ", false),
        "psi" => ("ψ", false),
        "omega" => ("ω", false),
        // Greek uppercase
        "Gamma" => ("Γ", false),
        "Delta" => ("Δ", false),
        "Theta" => ("Θ", false),
        "Lambda" => ("Λ", false),
        "Xi" => ("Ξ", false),
        "Pi" => ("Π", false),
        "Sigma" => ("Σ", false),
        "Upsilon" => ("Υ", false),
        "Phi" => ("Φ", false),
        "Psi" => ("Ψ", false),
        "Omega" => ("Ω", false),
        // Calculus, physics, misc symbols
        "infty" => ("∞", false),
        "partial" => ("∂", false),
        "nabla" => ("∇", false),
        "hbar" => ("ℏ", false),
        "ell" => ("ℓ", false),
        "degree" | "circ" => ("°", false),
        "angle" => ("∠", false),
        "perp" => ("⊥", false),
        "parallel" => ("∥", false),
        "prime" => ("′", false),
        "forall" => ("∀", false),
        "exists" => ("∃", false),
        "emptyset" | "varnothing" => ("∅", false),
        "neg" | "lnot" => ("¬", false),
        "dots" | "ldots" => ("…", false),
        "cdots" => ("⋯", false),
        "vdots" => ("⋮", false),
        "ddots" => ("⋱", false),
        // Operators & relations (with breathing room)
        "therefore" => ("∴", true),
        "because" => ("∵", true),
        "pm" => ("±", true),
        "mp" => ("∓", true),
        "times" => ("×", true),
        "cdot" => ("·", true),
        "div" => ("÷", true),
        "neq" | "ne" => ("≠", true),
        "approx" => ("≈", true),
        "equiv" => ("≡", true),
        "cong" => ("≅", true),
        "sim" => ("∼", true),
        "simeq" => ("≃", true),
        "propto" => ("∝", true),
        "le" | "leq" => ("≤", true),
        "ge" | "geq" => ("≥", true),
        "ll" => ("≪", true),
        "gg" => ("≫", true),
        "to" | "rightarrow" => ("→", true),
        "leftarrow" => ("←", true),
        "leftrightarrow" => ("↔", true),
        "Rightarrow" | "implies" => ("⇒", true),
        "Leftarrow" => ("⇐", true),
        "Leftrightarrow" | "iff" => ("⇔", true),
        "mapsto" => ("↦", true),
        "in" => ("∈", true),
        "notin" => ("∉", true),
        "subset" => ("⊂", true),
        "subseteq" => ("⊆", true),
        "supset" => ("⊃", true),
        "supseteq" => ("⊇", true),
        "cup" => ("∪", true),
        "cap" => ("∩", true),
        "land" | "wedge" => ("∧", true),
        "lor" | "vee" => ("∨", true),
        _ => return None,
    })
}

/// Render a LaTeX math string into a GPUI element.
///
/// Uses `mitex` + `typst` + `typst-svg` for authentic OpenType MATH layout
/// (New Computer Modern Math), falling back cleanly to the lightweight native
/// AST renderer while the user is mid-typing incomplete LaTeX.
pub fn render_math(src: &str, font_size: f32, display: bool, t: &Theme) -> AnyElement {
    if let Some(rendered) =
        super::typst_view::render_latex_math_svg(src, font_size, display, t.text_primary)
    {
        let max_h = if display {
            font_size * 3.6
        } else {
            font_size * 1.75
        };
        let scale = if rendered.height > max_h && rendered.height > 1.0 {
            max_h / rendered.height
        } else {
            1.0
        };
        let w = (rendered.width * scale).round().max(1.0);
        let h = (rendered.height * scale).round().max(1.0);
        return img(ImageSource::Image(rendered.image))
            .w(px(w))
            .h(px(h))
            .flex_shrink_0()
            .object_fit(ObjectFit::Contain)
            .into_any_element();
    }
    let nodes = parse_latex_math(src);
    let base_size = if display { font_size * 1.04 } else { font_size };
    render_nodes(&nodes, base_size, false, t)
}

fn render_nodes(nodes: &[MathNode], size: f32, bold: bool, t: &Theme) -> AnyElement {
    let mut row = div()
        .flex()
        .flex_row()
        .items_center()
        .font_family(FONT_SERIF)
        .text_size(px(size))
        .line_height(px(size * 1.12))
        .text_color(rgba(t.text_primary))
        .whitespace_nowrap();
    if bold {
        row = row.font_weight(WEIGHT_MEDIUM);
    }
    for (idx, node) in nodes.iter().enumerate() {
        let prev_is_op = idx == 0 || matches!(nodes[idx - 1], MathNode::Op(_) | MathNode::Punct(_));
        row = row.child(render_node(node, size, bold, prev_is_op, t));
    }
    row.into_any_element()
}

fn render_node(
    node: &MathNode,
    size: f32,
    bold: bool,
    prev_is_op: bool,
    t: &Theme,
) -> AnyElement {
    let weight = if bold {
        WEIGHT_MEDIUM
    } else {
        FontWeight::NORMAL
    };
    match node {
        MathNode::Ident(s) => div()
            .font_family(FONT_SERIF)
            .italic()
            .font_weight(weight)
            .text_size(px(size))
            .line_height(px(size * 1.12))
            .child(s.clone())
            .into_any_element(),
        MathNode::Number(s) | MathNode::Text(s) | MathNode::Symbol(s) | MathNode::Punct(s) => div()
            .font_family(FONT_SERIF)
            .font_weight(weight)
            .text_size(px(size))
            .line_height(px(size * 1.12))
            .child(s.clone())
            .into_any_element(),
        MathNode::Bold(inner) => render_nodes(inner, size, true, t),
        MathNode::Op(s) => {
            // Unary minus (e.g. `-\mathrm{d}U`) gets tight spacing; binary ops get symmetric space.
            let pad = if s == "−" && prev_is_op {
                px(0.5)
            } else {
                px(size * 0.22)
            };
            div()
                .font_family(FONT_SERIF)
                .font_weight(weight)
                .text_size(px(size))
                .line_height(px(size * 1.12))
                .px(pad)
                .child(s.clone())
                .into_any_element()
        }
        MathNode::BigOp(s) => div()
            .font_family(FONT_SERIF)
            .font_weight(weight)
            .text_size(px(size * 1.28))
            .line_height(px(size * 1.28))
            .pr(px(size * 0.12))
            .child(s.clone())
            .into_any_element(),
        MathNode::Space(em) => div().w(px(size * *em)).into_any_element(),
        MathNode::Group(inner) => render_nodes(inner, size, bold, t),
        MathNode::Overline(inner) => div()
            .border_t_1()
            .border_color(rgba(t.text_primary))
            .pt(px(1.))
            .child(render_nodes(inner, size, bold, t))
            .into_any_element(),
        MathNode::Frac { num, den } => {
            let sub_size = (size * 0.68).max(8.5);
            div()
                .mx(px(size * 0.14))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .px(px(2.))
                        .pb(px(0.5))
                        .child(render_nodes(num, sub_size, bold, t)),
                )
                .child(div().w_full().h(px(1.)).bg(rgba(t.text_primary)))
                .child(
                    div()
                        .px(px(2.))
                        .pt(px(0.5))
                        .child(render_nodes(den, sub_size, bold, t)),
                )
                .into_any_element()
        }
        MathNode::Sqrt { index, body } => {
            let idx_size = (size * 0.58).max(8.0);
            div()
                .flex()
                .flex_row()
                .items_center()
                .when_some(index.as_ref(), |el, idx_nodes| {
                    el.child(
                        div()
                            .mb(px(size * 0.45))
                            .mr(px(-size * 0.12))
                            .child(render_nodes(idx_nodes, idx_size, bold, t)),
                    )
                })
                .child(
                    div()
                        .font_family(FONT_SERIF)
                        .text_size(px(size * 1.08))
                        .line_height(px(size * 1.08))
                        .child("√"),
                )
                .child(
                    div()
                        .border_t_1()
                        .border_color(rgba(t.text_primary))
                        .px(px(2.))
                        .child(render_nodes(body, size * 0.94, bold, t)),
                )
                .into_any_element()
        }
        MathNode::Script { base, sup, sub } => {
            let script_size = (size * 0.68).max(8.5);
            let mut row = div().flex().flex_row().items_center().child(render_node(
                base,
                size,
                bold,
                prev_is_op,
                t,
            ));
            match (sup.as_ref(), sub.as_ref()) {
                (Some(sup_nodes), Some(sub_nodes)) => {
                    row = row.child(
                        div()
                            .flex()
                            .flex_col()
                            .items_start()
                            .justify_center()
                            .ml(px(0.5))
                            .child(render_nodes(sup_nodes, script_size, bold, t))
                            .child(render_nodes(sub_nodes, script_size, bold, t)),
                    );
                }
                (Some(sup_nodes), None) => {
                    row = row.child(
                        div()
                            .mb(px(size * 0.42))
                            .ml(px(0.5))
                            .child(render_nodes(sup_nodes, script_size, bold, t)),
                    );
                }
                (None, Some(sub_nodes)) => {
                    row = row.child(
                        div()
                            .mt(px(size * 0.36))
                            .ml(px(0.5))
                            .child(render_nodes(sub_nodes, script_size, bold, t)),
                    );
                }
                (None, None) => {}
            }
            row.into_any_element()
        }
    }
}

/// Suppress unused import warning on `FontStyle` if needed.
#[allow(dead_code)]
fn _italic_style() -> FontStyle {
    FontStyle::Italic
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_physics_formulas_and_display_blocks() {
        assert_eq!(
            parse_display_math_line("  $$PE = \\frac{1}{2}kx^2$$  "),
            Some("PE = \\frac{1}{2}kx^2")
        );
        assert_eq!(parse_display_math_line("$U$"), None);

        let nodes = parse_latex_math(r"PE = \frac{1}{2}kx^2");
        assert!(nodes.iter().any(|n| matches!(n, MathNode::Frac { .. })));
        assert!(nodes.iter().any(|n| matches!(n, MathNode::Script { sup: Some(_), .. })));

        let diff = parse_latex_math(r"F=\frac{-\mathrm{d}U}{\mathrm{d}{x}}");
        assert!(diff.iter().any(|n| matches!(n, MathNode::Frac { .. })));

        let therefore = parse_latex_math(r"\therefore F=kx");
        assert_eq!(therefore[0], MathNode::Op("∴".into()));

        let delta = parse_latex_math(r"J = \Delta{p}=area=m\Delta{v}=F\Delta{t}");
        assert!(delta.iter().any(|n| matches!(n, MathNode::Symbol(s) if s == "Δ")));

        let integral = parse_latex_math(r"W=\int{F}dx");
        assert!(integral.iter().any(|n| matches!(n, MathNode::BigOp(s) if s == "∫")));
    }
}
