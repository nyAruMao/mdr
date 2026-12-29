use std::io::Write;
use std::process::{Command, Stdio};
fn run(input: &str, flags: &[&str]) -> String {
    let mut p = Command::new(env!("CARGO_BIN_EXE_mdr"))
        .args(flags)
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    p.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    let out = p.wait_with_output().unwrap();
    assert!(out.status.success());
    String::from_utf8(out.stdout).unwrap()
}
fn plain(input: &str) -> String {
    run(input, &["--plain", "--images", "off"])
}
#[test]
fn markdown() {
    assert_eq!(
        plain("- **bold** and *italic*\n- second\n  - nested\n"),
        "• bold and italic\n• second\n  • nested\n"
    );
    assert_eq!(plain("> hello\n> world"), "│ hello\n│ world\n");
}
#[test]
fn table_literals_and_links() {
    let input =
        "|link|description|\n|---|---|\n|[web](https://example.org)|![图](offline.png) $x^2$|";
    let out = plain(input);
    assert!(out.contains("web (https://example.org)"));
    assert!(out.contains("![图](offline.png) x²"));
    assert!(!out.contains('\x1b'));
}
#[test]
fn controls() {
    assert_eq!(plain("hello \x1b[31mred"), "hello [31mred\n");
    assert!(!plain("$\\bad\x1b[2J$ ![](%1B%5B2J)").contains('\x1b'));
}
#[test]
fn currency_and_code() {
    assert_eq!(
        plain(r"$5 to $10, \$x\$ and `$a^2$` then $b^2$"),
        "$5 to $10, $x$ and $a^2$ then b²\n"
    );
    assert_eq!(plain("~~~py\n'$x^2$'\n~~~"), "  '$x^2$'\n");
}
#[test]
fn inline() {
    assert_eq!(
        plain(r"**向量** $\alpha_i^2 \in \mathbb{R}$ 与 \(\sqrt{x^2+y^2}\)"),
        "向量 αᵢ² ∈ ℝ 与 √(x²+y²)\n"
    );
    assert_eq!(plain(r"$\frac{a+b}{2}$"), "(a+b)/(2)\n");
}
#[test]
fn mathml_alphabets_and_operators_stay_text_without_a_terminal() {
    let doc = r"输入 $\mathcal X$ 输出 $\mathcal{Y}$ 族 $\mathcal F$，$e^{i\pi} + 1 = 0$";
    let text = "输入 𝒳 输出 𝒴 族 ℱ，e^{iπ} + 1 = 0\n";
    assert_eq!(plain(doc), text);
    assert_eq!(run(doc, &["--images", "kitty"]), text);
    assert_eq!(
        plain(
            r"$\mathbb E$ $\mathfrak{g}$ $\mathbf{x}$ $\boldsymbol{\alpha}$ $\mathsf{X}$ $\mathscr{G}$"
        ),
        "𝔼 𝔤 𝐱 𝜶 𝖷 𝒢\n"
    );
    assert_eq!(
        plain(
            r"$\mathcal{F}_\theta \subseteq \mathbb{R}^d$ and $X_n\xrightarrow{\mathrm{a.s.}} X$"
        ),
        "ℱ_{θ} ⊆ ℝᵈ and Xₙ →^{a.s.} X\n"
    );
    assert_eq!(
        plain(
            r"$\sin x \to \cos\theta$ and $\operatorname{Var}(X)$, $\widetilde F \coloneqq \hat x$"
        ),
        "sin x → cos θ and Var(X), F\u{303} ≔ x\u{302}\n"
    );
    assert_eq!(
        plain(r"\(\mathcal X\) and `$\mathcal X$`"),
        "𝒳 and $\\mathcal X$\n"
    );
}
#[test]
fn scripted_fractions_and_numbered_equations_preserve_their_layout() {
    assert_eq!(
        plain(r"$$\left(\frac R\gamma\right)^2\tag{2.9}$$"),
        "  ⎛ R ⎞²\n  ⎜ ─ ⎟   (2.9)\n  ⎝ γ ⎠\n"
    );
    assert_eq!(
        run(
            r"$$\mathcal F=\{P\mid P_\theta(Y\mid X)\}\tag{1.4}$$",
            &["--images", "kitty"]
        ),
        "  ℱ = {P ∣ P_{θ}(Y ∣ X)}  (1.4)\n"
    );
}
#[test]
fn piped_display_math_has_no_centering_padding() {
    assert_eq!(plain(r"$$x^2$$"), "  x²\n");
    let image = run(r"$$\sqrt[3]{x}$$", &["--images", "kitty"]);
    assert!(image.starts_with("\x1b_Ga=T,f=100,t=d,c="));
}
#[test]
fn malformed() {
    for t in [
        r"$\unknown{x_i}$",
        r"\(\frac{x}\)",
        r"$a^2^3$",
        r"$$\begin{foo}x\end{foo}$$",
    ] {
        assert_eq!(plain(t).trim(), t);
    }
}
#[test]
fn nested_lists_and_code_tab_stops() {
    assert_eq!(
        plain("- > first\n  > next\n- > second"),
        "• │ first\n  │ next\n• │ second\n"
    );
    assert_eq!(
        plain("- ~~~sh\n  echo hi\n  ~~~\n- ![plot](missing.png)"),
        "•   echo hi\n• [image: plot]\n"
    );
    assert_eq!(
        plain("1. first\n   second\n   - child\n2. last"),
        "1. first\n   second\n   • child\n2. last\n"
    );
    assert_eq!(
        plain("~~~\na\tb\tcd\n中文\te\n~~~"),
        "  a   b   cd\n  中文    e\n"
    );
    assert_eq!(
        plain("[![plot](missing.png)](#figure)"),
        "[image: plot] (#figure)\n"
    );
}

#[test]
fn kitty() {
    let data = run("![example](waves.png)", &["--images", "kitty"]);
    assert!(data.starts_with("\x1b_Ga=T,f=100,t=d,c="));
    assert!(data.contains("q=2,m=1;") && data.contains("\x1b_Gm=0,q=2;"));
    assert!(data.trim_end_matches('\n').ends_with("\x1b\\"));
    assert_eq!(
        run("![missing](none.png)", &["--images", "kitty"]),
        "[image unavailable: missing]\n"
    );
}
#[test]
fn independent_binary() {
    let output = Command::new(env!("CARGO_BIN_EXE_mdr"))
        .env_clear()
        .env("PATH", "")
        .current_dir(std::env::temp_dir())
        .args([
            "--images",
            "kitty",
            concat!(env!("CARGO_MANIFEST_DIR"), "/demo.md"),
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert_eq!(text.matches("\x1b_Ga=T").count(), 2);
    assert!(!text.contains("begin{cases}"));
}
