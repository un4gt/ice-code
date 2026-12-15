set default-list

[windows]
set shell := ['pwsh', '-NoLogo', '-NoProfile', '-CommandWithArgs']
[unix]
set shell := ['bash', '-eu', '-c']

export CARGO_BUILD_JOBS := env('CARGO_BUILD_JOBS', '4')

# Pass arguments as separate values. PowerShell includes the recipe name before the profile.
forward := if os() == 'windows' { '@($args | Select-Object -Skip 2)' } else { '"${@:2}"' }

# 启动桌面端，支持 --desktop-release。用 -- 传递应用参数。
[arg('profile', long='desktop-release', value='desktop-release')]
[positional-arguments]
run profile='dev' *args: (_grammars profile)
    cargo run --locked -p ice-desktop --profile {{ profile }} -- {{ forward }}

# 用 nextest 测试工作区，支持 --desktop-release。用 -- 传递筛选条件。
[arg('profile', long='desktop-release', value='desktop-release')]
[env('GIT_CONFIG_GLOBAL', if os() == 'windows' { 'NUL' } else { '/dev/null' })]
[env('GIT_CONFIG_NOSYSTEM', '1')]
[env('NEXTEST_TEST_THREADS', env('NEXTEST_TEST_THREADS', '2'))]
[positional-arguments]
test profile='test' *args: (_grammars profile)
    cargo nextest run --locked --no-fail-fast --cargo-profile {{ profile }} {{ forward }}

_grammars profile:
    cargo build --locked -p ice-grammars --lib --profile {{ profile }}
