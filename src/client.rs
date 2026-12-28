/*
Copyright (c) 2026 Daniel Oppermann

Permission is hereby granted, free of charge, to any person obtaining a copy of
this software and associated documentation files (the "Software"), to deal in
the Software without restriction, including without limitation the rights to
use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of
the Software, and to permit persons to whom the Software is furnished to do so,
subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS
FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR
COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER
IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN
CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
*/

use std::fs::{self, File};
use std::path::Path;

use crate::Result;
use crate::cfg::{Cfg, Proto};
use crate::ftp::Ftp;
use crate::sftp::Sftp;

pub trait Client {
    fn ls(&mut self, path: Option<&str>) -> Result<Vec<String>>;
    fn get(&mut self, remote: &str, local: &Path) -> Result<u64>;
    fn put(&mut self, local: &Path, remote: &str) -> Result<u64>;
    fn rm(&mut self, remote: &str) -> Result<()>;
    fn mkdir(&mut self, remote: &str) -> Result<()>;
    fn rmdir(&mut self, remote: &str) -> Result<()>;
    fn pwd(&mut self) -> Result<String>;
    fn cd(&mut self, remote: &str) -> Result<()>;
    fn quit(&mut self) -> Result<()>;
}

pub fn open(cfg: &Cfg) -> Result<Box<dyn Client>> {
    match cfg.protocol {
        Proto::Ftp => Ok(Box::new(Ftp::open(cfg)?)),
        Proto::Sftp => Ok(Box::new(Sftp::open(cfg)?)),
    }
}

pub(crate) fn create_local(path: &Path) -> Result<File> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    Ok(File::create(path)?)
}
