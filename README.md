# iftp

Rust CLI for common FTP operations with a TOML config file.

`iftp` uses [`suppaftp`](https://crates.io/crates/suppaftp) instead of the older `ftp` crate (the crate I initially started this project with a while ago) because `suppaftp` is maintained! :)

## Config

By default, `iftp` looks for:

1. `ftp.toml`
2. `~/.config/iftp/config.toml`

Pass a specific config with `-c`:

```sh
iftp -c ./ftp.toml ls
```

See [`ftp.toml.example`](ftp.toml.example).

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
