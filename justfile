set default-list
set positional-arguments

[windows]
set shell := ['pwsh', '-NoLogo', '-NoProfile', '-CommandWithArgs']
[unix]
set shell := ['bash', '-eu', '-c']

export CARGO_BUILD_JOBS := env('CARGO_BUILD_JOBS', '4')

# 跳过命令名和 profile。PowerShell 把命令名放在 $args[0]，Bash 放在 $0。
forward := if os() == 'windows' { '@($args | Select-Object -Skip 2)' } else { '"${@:2}"' }

# 启动桌面端（-r 优化构建，-- 后接应用参数）
[arg('profile', long='desktop-release', short='r', value='desktop-release')]
run profile='dev' *args: (_grammars profile)
    cargo run --locked -p ice-desktop --profile {{ profile }} -- {{ forward }}

# 测试工作区（-r 优化构建，-- 后接 nextest 参数）
[arg('profile', long='desktop-release', short='r', value='desktop-release')]
[env('GIT_CONFIG_GLOBAL', if os() == 'windows' { 'NUL' } else { '/dev/null' })]
[env('GIT_CONFIG_NOSYSTEM', '1')]
[env('NEXTEST_TEST_THREADS', env('NEXTEST_TEST_THREADS', '2'))]
test profile='test' *args: (_grammars profile)
    cargo nextest run --locked --no-fail-fast --cargo-profile {{ profile }} {{ forward }}

_grammars profile:
    cargo build --locked -p ice-grammars --lib --profile {{ profile }}
