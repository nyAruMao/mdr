# Mermaid 13.0.0

The compressed classic browser bundle includes Mermaid's MIT license and the
upstream third-party notices. It ships inside the executable. To reproduce
from the [npm release](https://registry.npmjs.org/mermaid/13.0.0), run in this directory:

```sh
curl -fsSL https://registry.npmjs.org/mermaid/-/mermaid-13.0.0.tgz -o mermaid.tgz
test "$(openssl dgst -sha512 -binary mermaid.tgz | openssl base64 -A)" = "0Uk8PJOpT+swi1Pl+tuja0rpeBFNpC8KXNQwFqyBvggxR3ywmM6fA4JJDSJCTjFvPHSjlly7dsuedjHZR4GGIQ==" || exit 1
tar xOf mermaid.tgz package/LICENSE > mermaid.LICENSE
{
  printf '/*! Mermaid 13.0.0\n'
  cat mermaid.LICENSE
  printf '\n*/\n'
  tar xOf mermaid.tgz package/dist/mermaid.min.js
} | gzip -9n > mermaid.min.js.gz
```

# STIX Two Math

The local reader serves the unmodified `latex_rust::STIX_TWO_MATH_OTF` static
used by the terminal renderer. Its [SIL Open Font License](STIXTwoMath.OFL.txt)
is copied from `fonts/stix-two-math/OFL.txt` in latex-rust 3.1.0 and is also
available at `STIXTwoMath.OFL.txt` relative to the document URL.
