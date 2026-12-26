//! Extra fence names using the same four theme colours as other code.

use super::{Lang, Tint, C_LIKE, HASH};

pub(super) fn language(name: &str) -> Option<Lang> {
    Some(match name {
        "ps1" | "powershell" | "pwsh" => Lang {
            words: "begin break catch class continue data do dynamicparam else elseif end enum exit filter finally for \
                    foreach from function if in param process return switch throw trap try until using var while \
                    true false null Write-Host Write-Output Write-Error Get-ChildItem Get-Content Get-Item Get-Process \
                    Where-Object Select-Object ForEach-Object Set-Location Test-Path Import-Module",
            block: Some(("<#", "#>")),
            any_case: true,
            ..HASH
        },
        "bat" | "batch" | "cmd" => Lang {
            words: "assoc break call cd chdir cls color copy date del dir echo else endlocal errorlevel exist exit \
                    for goto if in mkdir move not off on pause popd pushd ren set setlocal shift start title type",
            line: &["::"],
            quotes: &["\""],
            any_case: true,
            ..HASH
        },
        "zig" => Lang {
            words: "align allowzero and anyframe anytype asm async await break callconv catch comptime const continue \
                    defer else enum errdefer error export extern false fn for if inline linksection noalias noinline \
                    nosuspend null opaque or orelse packed pub resume return struct suspend switch test threadlocal \
                    true try undefined union unreachable usingnamespace var volatile while bool void u8 u32 usize",
            block: None,
            ..C_LIKE
        },
        "graphql" | "gql" => Lang {
            words: "query mutation subscription fragment on schema type input interface union enum scalar extend \
                    directive implements repeatable true false null ID String Boolean Int Float",
            quotes: &["\"\"\"", "\""],
            ..HASH
        },
        "haskell" | "hs" => Lang {
            words: "as case class data default deriving do else family forall foreign hiding if import in infix \
                    infixl infixr instance let module newtype of qualified then type where True False Just Nothing",
            line: &["--"],
            block: Some(("{-", "-}")),
            quotes: &["\""],
            ..C_LIKE
        },
        "elixir" | "ex" | "exs" => Lang {
            words: "after alias and case catch cond def defp defmacro defmodule do else end false fn for if import \
                    in nil not or quote raise receive require rescue true try unless unquote use when with",
            quotes: &["\"\"\"", "\"", "'"],
            ..HASH
        },
        "r" | "rscript" => Lang {
            words: "break else FALSE for function if in Inf NA NaN next NULL repeat return TRUE while library require",
            ..HASH
        },
        "perl" | "pl" => Lang {
            words: "and begin bless continue do each else elsif eval exit for foreach if last local my next no not \
                    or our package print printf require return say state sub undef unless until use while",
            ..HASH
        },
        "glsl" | "vert" | "frag" | "hlsl" => Lang {
            words: "#define #extension #include #version attribute bool break buffer case const continue default \
                    discard do else false float for if in inout int layout mat2 mat3 mat4 out precision return \
                    sampler2D struct switch true uint uniform varying vec2 vec3 vec4 void while float2 float3 float4",
            ..C_LIKE
        },
        "asm" | "x86asm" | "nasm" => Lang {
            words: "add and bits call cmp db dec div dq dw dd end equ extern global idiv imul inc int ja jb je \
                    jg jl jmp jne jnz jz lea mov movzx mul neg nop not or pop push ret section shl shr sub syscall \
                    test xor eax ebx ecx edx esp ebp esi edi rax rbx rcx rdx rsp rbp rsi rdi",
            line: &[";"],
            any_case: true,
            ..HASH
        },
        "cmake" => Lang {
            words: "add_executable add_library add_subdirectory cmake_minimum_required else elseif endforeach endif \
                    endfunction find_package foreach function if include install message option project set \
                    target_compile_options target_include_directories target_link_libraries VERSION REQUIRED PRIVATE PUBLIC",
            block: Some(("#[[", "]]")),
            any_case: true,
            ..HASH
        },
        _ => return None,
    })
}

/// Additions use the string colour, deletions the number colour. One range
/// for a whole run of like lines, including any final newline.
pub(super) fn diff(code: &str) -> Vec<(std::ops::Range<usize>, Tint)> {
    let mut out: Vec<(std::ops::Range<usize>, Tint)> = Vec::new();
    let mut end = 0;
    for line in code.split_inclusive('\n') {
        let start = end;
        end += line.len();
        let tint = if line.starts_with("@@") {
            Tint::Keyword
        } else if ["diff ", "index ", "--- ", "+++ "].iter().any(|s| line.starts_with(s)) {
            Tint::Comment
        } else if line.starts_with('+') {
            Tint::Str
        } else if line.starts_with('-') {
            Tint::Number
        } else {
            continue;
        };
        match out.last_mut() {
            Some((r, t)) if *t == tint && r.end == start => r.end = end,
            _ => out.push((start..end, tint)),
        }
    }
    out
}
