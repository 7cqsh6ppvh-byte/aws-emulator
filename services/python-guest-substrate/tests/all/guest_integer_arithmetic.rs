// SPDX-License-Identifier: CC0-1.0

//! What a guest's own INTEGERS compute, in the contained interpreter the services that run
//! caller-supplied Python share.
//!
//! Python integers are arbitrary-precision, so every one of these results is produced by the
//! arithmetic release this crate's manifest pins — the single copy of it the build holds. The
//! expectations are computed HERE, in Rust, and never read off the interpreter: machine-word
//! arithmetic for the magnitudes that fit one, and digit counts, modular residues and the
//! defining inequality of an integer square root for the magnitudes that do not. The rows of
//! each table differ in magnitude, sign and form, so what is asserted is the arithmetic over
//! the class rather than one value of it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use python_guest_substrate::contained_interpreter;
use rustpython_vm::builtins::PyModuleDef;
use rustpython_vm::compiler::Mode;
use rustpython_vm::VirtualMachine;

/// The native modules these runs need: the interpreter's own machinery, and `math`, whose
/// integer functions are the arithmetic the guest reaches through the standard library.
const ALLOWED_NATIVE_MODULES: &[&str] = &[
    "_abc",
    "_ast",
    "_codecs",
    "_collections",
    "_functools",
    "_imp",
    "_io",
    "_operator",
    "_sre",
    "_stat",
    "_string",
    "_types",
    "_typing",
    "_warnings",
    "_weakref",
    "errno",
    "itertools",
    "marshal",
    "time",
    "math",
];

/// One expression a guest evaluates, and what it must come to.
struct Case {
    /// What this row is about, named in every assertion it fails.
    name: &'static str,
    /// The Python expression, evaluated as the guest's own code.
    expression: String,
    /// What this host computed independently of the interpreter.
    expected: String,
}

/// The magnitudes the second table spans, as powers of two: the machine-word boundary, the
/// width a wide machine integer still reaches, an odd width (so the integer square root of
/// the power is irrational), and two widths no machine integer holds at all.
const WIDE_EXPONENTS: &[u32] = &[128, 256, 521, 1024, 4096];

/// A modulus every residue below is taken against: a prime small enough that a product of two
/// residues stays inside this host's own arithmetic.
const MODULUS: u128 = 1_000_000_007;

#[test]
fn guest_integers_across_the_machine_word_boundary() {
    let word = 1u128 << 64;
    let signed_ceiling = u128::MAX >> 1;
    let negative = -((1i128 << 100) + 1);
    let divisor = 1i128 << 50;
    let hundredth_power = 1u128 << 100;
    let cases = vec![
        Case {
            name: "a power of two at the machine-word boundary",
            expression: "2 ** 64".to_owned(),
            expected: word.to_string(),
        },
        Case {
            name: "the largest value a signed machine integer holds",
            expression: "2 ** 127 - 1".to_owned(),
            expected: signed_ceiling.to_string(),
        },
        Case {
            name: "a product of two word-sized factors",
            expression: "(2 ** 64 - 1) * (2 ** 63 - 1)".to_owned(),
            expected: (((1u128 << 64) - 1) * ((1u128 << 63) - 1)).to_string(),
        },
        Case {
            name: "a quotient back across the boundary",
            expression: "(2 ** 126) // (2 ** 63)".to_owned(),
            expected: (1u128 << 63).to_string(),
        },
        Case {
            name: "a residue modulo a word-sized divisor",
            expression: "(2 ** 127 - 1) % (2 ** 31 - 1)".to_owned(),
            expected: (signed_ceiling % ((1u128 << 31) - 1)).to_string(),
        },
        Case {
            name: "a decimal literal parsed back and stepped",
            expression: format!("int('{hundredth_power}') + 1"),
            expected: (hundredth_power + 1).to_string(),
        },
        Case {
            name: "floor division of a negative, which rounds away from zero",
            expression: "(-(2 ** 100) - 1) // (2 ** 50)".to_owned(),
            expected: negative.div_euclid(divisor).to_string(),
        },
        Case {
            name: "the remainder of a negative, which is never negative",
            expression: "(-(2 ** 100) - 1) % (2 ** 50)".to_owned(),
            expected: negative.rem_euclid(divisor).to_string(),
        },
        Case {
            name: "a right shift of an absolute value",
            expression: "abs(-(2 ** 96)) >> 32".to_owned(),
            expected: word.to_string(),
        },
        Case {
            name: "the bit length of a Mersenne number",
            expression: "(2 ** 89 - 1).bit_length()".to_owned(),
            expected: "89".to_owned(),
        },
        Case {
            name: "big-endian bytes read back as one integer",
            expression: r"int.from_bytes(b'\xff' * 12, 'big')".to_owned(),
            expected: ((1u128 << 96) - 1).to_string(),
        },
        Case {
            name: "an integer written back out as big-endian bytes",
            expression: "(2 ** 100).to_bytes(13, 'big').hex()".to_owned(),
            expected: hexadecimal(&hundredth_power.to_be_bytes()[3..]),
        },
        Case {
            name: "a power taken with a modulus",
            expression: format!("pow(3, 1000, {MODULUS})"),
            expected: power_mod(3, 1000, MODULUS).to_string(),
        },
    ];
    assert_evaluated(&cases);
}

#[test]
fn guest_integers_wider_than_any_machine_word() {
    let mut cases = Vec::new();
    for &exponent in WIDE_EXPONENTS {
        cases.push(Case {
            name: "the decimal digits a power of two is written with",
            expression: format!("len(str(2 ** {exponent}))"),
            expected: decimal_digits_of_power_of_two(exponent).to_string(),
        });
        cases.push(Case {
            name: "the residue of a power of two",
            expression: format!("(2 ** {exponent}) % {MODULUS}"),
            expected: power_mod(2, exponent, MODULUS).to_string(),
        });
        cases.push(Case {
            name: "a power of two shifted back down to a single digit",
            expression: format!("(2 ** {exponent}) >> ({exponent} - 3)"),
            expected: "8".to_owned(),
        });
        cases.push(Case {
            name: "the set bits of a Mersenne number",
            expression: format!("bin((2 ** {exponent}) - 1).count('1')"),
            expected: exponent.to_string(),
        });
        cases.push(Case {
            name: "the defining inequality of an integer square root",
            expression: format!(
                "math.isqrt(2 ** {exponent}) ** 2 <= 2 ** {exponent} \
                 < (math.isqrt(2 ** {exponent}) + 1) ** 2"
            ),
            expected: "True".to_owned(),
        });
        cases.push(Case {
            name: "a sum that carries across every word of the value",
            expression: format!("(2 ** {exponent} - 1) + 1 == 2 ** {exponent}"),
            expected: "True".to_owned(),
        });
    }
    assert_evaluated(&cases);
}

#[test]
fn guest_math_module_integer_functions() {
    let root = ((1u128 << 70) - 1) % MODULUS;
    let squared = root * root % MODULUS;
    let cases = vec![
        Case {
            name: "the integer square root of a square beyond a machine word",
            expression: "math.isqrt((2 ** 70 - 1) ** 2)".to_owned(),
            expected: ((1u128 << 70) - 1).to_string(),
        },
        Case {
            name: "the residue of that square, so the square itself is checked too",
            expression: format!("((2 ** 70 - 1) ** 2) % {MODULUS}"),
            expected: squared.to_string(),
        },
        Case {
            name: "the residue of a factorial no machine word holds",
            expression: format!("math.factorial(40) % {MODULUS}"),
            expected: factorial_mod(40, MODULUS).to_string(),
        },
        Case {
            name: "the decimal digits a large factorial is written with",
            expression: "len(str(math.factorial(100)))".to_owned(),
            expected: decimal_digits_of_factorial(100).to_string(),
        },
        Case {
            name: "a greatest common divisor of word-crossing arguments",
            expression: "math.gcd(2 ** 64, 3 * 2 ** 32)".to_owned(),
            expected: greatest_common_divisor(1u128 << 64, 3 * (1u128 << 32)).to_string(),
        },
        Case {
            name: "a greatest common divisor of two Mersenne numbers",
            expression: "math.gcd(2 ** 90 - 1, 2 ** 60 - 1)".to_owned(),
            expected: greatest_common_divisor((1u128 << 90) - 1, (1u128 << 60) - 1).to_string(),
        },
    ];
    assert_evaluated(&cases);
}

/// Evaluate every case in ONE contained interpreter and assert each came to what this host
/// computed for it.
fn assert_evaluated(cases: &[Case]) {
    let contained = Arc::new(AtomicBool::new(false));
    let interpreter = contained_interpreter(
        ALLOWED_NATIVE_MODULES,
        |_vm: &VirtualMachine| -> Vec<&'static PyModuleDef> { Vec::new() },
        &contained,
    );
    assert!(
        contained.load(Ordering::SeqCst),
        "the interpreter's native surface was not narrowed, so no guest code may run in it"
    );
    interpreter.enter(|vm| {
        let scope = vm.new_scope_with_builtins();
        let evaluate = |source: &str| -> String {
            // Taken as text by the interpreter itself, so a value of any magnitude is
            // compared digit for digit with what this host computed.
            let code = vm
                .compile(&format!("str({source})"), Mode::Eval, "<case>".to_owned())
                .unwrap_or_else(|error| {
                    panic!("case {source:?}: the expression does not compile: {error}")
                });
            match vm.run_code_obj(code, scope.clone()) {
                Ok(value) => value.try_into_value::<String>(vm).unwrap_or_else(|_| {
                    panic!("case {source:?}: the value cannot be written as text")
                }),
                Err(raised) => {
                    let mut rendered = String::new();
                    if vm.write_exception(&mut rendered, &raised).is_err() {
                        rendered.push_str("an exception that could not be rendered");
                    }
                    panic!("case {source:?}: the interpreter raised: {rendered}")
                }
            }
        };
        // `math` is reached by the rows that ask for it, imported once for the whole table.
        let prelude = vm
            .compile("import math", Mode::Exec, "<prelude>".to_owned())
            .expect("`import math` compiles");
        if let Err(raised) = vm.run_code_obj(prelude, scope.clone()) {
            let mut rendered = String::new();
            let _ = vm.write_exception(&mut rendered, &raised);
            panic!("the interpreter cannot import math: {rendered}");
        }
        for case in cases {
            let actual = evaluate(&case.expression);
            assert!(
                actual == case.expected,
                "case {:?} ({}): expected {:?}, got {:?}",
                case.name,
                case.expression,
                case.expected,
                actual
            );
        }
    });
}

/// `bytes` as the lower-case hexadecimal `bytes.hex()` answers.
fn hexadecimal(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// `base ** exponent % modulus`, computed on this host. `modulus` is small enough that a
/// product of two residues stays inside the arithmetic used here.
fn power_mod(base: u128, exponent: u32, modulus: u128) -> u128 {
    let mut factor = base % modulus;
    let mut left = exponent;
    let mut product = 1u128;
    while left > 0 {
        if left & 1 == 1 {
            product = product * factor % modulus;
        }
        factor = factor * factor % modulus;
        left >>= 1;
    }
    product
}

/// `n! % modulus`, computed on this host.
fn factorial_mod(n: u32, modulus: u128) -> u128 {
    (1..=u128::from(n)).fold(1u128, |product, factor| product * (factor % modulus) % modulus)
}

/// How many decimal digits `2 ** exponent` is written with: one more than its common
/// logarithm's whole part, which no power of two shares a boundary with.
fn decimal_digits_of_power_of_two(exponent: u32) -> u32 {
    let logarithm = f64::from(exponent) * std::f64::consts::LOG10_2;
    logarithm.floor() as u32 + 1
}

/// The same count for `n!`, from the logarithm of each of its factors.
fn decimal_digits_of_factorial(n: u32) -> u32 {
    let logarithm: f64 = (1..=n).map(|factor| f64::from(factor).log10()).sum();
    logarithm.floor() as u32 + 1
}

/// The greatest common divisor of `left` and `right`, computed on this host.
fn greatest_common_divisor(left: u128, right: u128) -> u128 {
    let mut held = left;
    let mut remainder = right;
    while remainder != 0 {
        let next = held % remainder;
        held = remainder;
        remainder = next;
    }
    held
}
