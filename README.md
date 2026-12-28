# iftp

Rust CLI for common FTP, FTPS, and SFTP operations with a TOML config file.

`iftp` uses [`suppaftp`](https://crates.io/crates/suppaftp) for FTP/FTPS (instead of the older `ftp` crate I initially started this project with, because `suppaftp` is maintained! :)) and [`russh`](https://crates.io/crates/russh) + [`russh-sftp`](https://crates.io/crates/russh-sftp) for SFTP.

## Config

By default, `iftp` looks for:

1. `ftp.toml`
2. `~/.config/iftp/config.toml`

Pass a specific config with `-c`:

```sh
iftp -c ./ftp.toml ls
```

See [`ftp.toml.example`](ftp.toml.example).

### SFTP

Set `protocol = "sftp"` (defaults to port `22`). Authenticate with `pass` (password or keyboard-interactive) or `key` (optional `pass` as passphrase). Host keys are verified against `~/.ssh/known_hosts` by default, or pinned with `host_key`:

```toml
protocol = "sftp"
host = "sftp.example.com"
user = "my-user"
pass = "my-password"
# key = "~/.ssh/id_ed25519"
# host_key = "SHA256:..."
remote_dir = "/"
local_dir = "."
```

## Usage

```sh
iftp ls
iftp ls uploads
iftp get /public_html/index.html
iftp get /public_html/index.html ./index.html
iftp put ./index.html
iftp put ./index.html index.html
iftp rm old.html
iftp mkdir assets
iftp rmdir empty-dir
iftp pwd
iftp cd /public_html
```
