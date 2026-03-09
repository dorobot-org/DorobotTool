use chrono::{Datelike, Timelike, Local};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub struct RotatingFileAppender {
    current_file: Option<File>,
    current_path: Option<PathBuf>,
}

impl Default for RotatingFileAppender {
    fn default() -> Self {
        Self::new()
    }
}

impl RotatingFileAppender {
    pub fn new() -> Self {
        Self {
            current_file: None,
            current_path: None,
        }
    }

    fn get_current_log_path() -> PathBuf {
        let now = Local::now();
        let year = now.year();
        let month = format!("{:02}", now.month());
        let day = format!("{:02}", now.day());
        let hour = format!("{:02}", now.hour());

        let dir_path = Path::new("logs").join(year.to_string()).join(&month).join(&day);

        let file_name = format!("{}.log", hour);
        dir_path.join(file_name)
    }

    fn ensure_file_open(&mut self) -> io::Result<()> {
        let expected_path = Self::get_current_log_path();

        // If the path has changed (e.g. hour rolled over), or file not opened yet
        if self.current_path.as_ref() != Some(&expected_path) || self.current_file.is_none() {
            if let Some(parent) = expected_path.parent() {
                fs::create_dir_all(parent)?;
            }

            let file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&expected_path)?;

            self.current_file = Some(file);
            self.current_path = Some(expected_path);
        }

        Ok(())
    }
}

impl Write for RotatingFileAppender {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.ensure_file_open()?;
        if let Some(file) = &mut self.current_file {
            file.write(buf)
        } else {
            Err(io::Error::other("Log file not open"))
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Some(file) = &mut self.current_file {
            file.flush()
        } else {
            Ok(())
        }
    }
}
