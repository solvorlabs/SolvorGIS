//! Stream Cairo SVG output to a file, in parts for large scenes. Every path keeps its own paint
//! attributes, so the file reads the same in tools that ignore CSS.

use std::{
    cell::RefCell,
    fs::File,
    io::{self, BufWriter, Write},
    path::Path,
    rc::Rc,
};

use anyhow::{Result, anyhow};
use cairo::{SvgSurface, SvgUnit};

pub(crate) fn surface(width: f64, height: f64, path: &Path) -> Result<SvgSurface> {
    let stream = BufWriter::new(File::create(path)?);
    let mut surface = SvgSurface::for_stream(width, height, stream)?;
    surface.set_document_unit(SvgUnit::Pt);
    Ok(surface)
}

pub(crate) fn finish(surface: SvgSurface) -> Result<()> {
    let stream = surface.finish_output_stream().map_err(io::Error::from)?;
    surface.status()?;
    let mut stream =
        stream.downcast::<BufWriter<File>>().map_err(|_| anyhow!("unexpected SVG output stream"))?;
    stream.flush()?;
    Ok(())
}

// Cairo records each SVG surface until it is finished. Finish runs of shapes separately and
// reuse their output as children of one SVG to keep the recording proportional to a run.
pub(crate) const PATHS_PER_PART: usize = 2048;
type SvgOutput = Rc<RefCell<BufWriter<File>>>;

pub(crate) struct Pen {
    cap: cairo::LineCap,
    join: cairo::LineJoin,
    fill_rule: cairo::FillRule,
}

impl Pen {
    pub(crate) fn save(cr: &cairo::Context) -> Self {
        Self { cap: cr.line_cap(), join: cr.line_join(), fill_rule: cr.fill_rule() }
    }

    pub(crate) fn apply(&self, cr: &cairo::Context) {
        cr.set_line_cap(self.cap);
        cr.set_line_join(self.join);
        cr.set_fill_rule(self.fill_rule);
    }
}

pub(crate) struct Document {
    output: SvgOutput,
    width: f64,
    height: f64,
    parts: usize,
}

impl Document {
    pub(crate) fn new(width: f64, height: f64, path: &Path) -> Result<Self> {
        let output = Rc::new(RefCell::new(BufWriter::new(File::create(path)?)));
        Ok(Self { output, width, height, parts: 0 })
    }

    pub(crate) fn part<T>(&mut self, draw: impl FnOnce(&cairo::Context) -> Result<T>) -> Result<T> {
        let part = Fragment::new(self.output.clone(), self.parts);
        let mut surface = SvgSurface::for_stream(self.width, self.height, part)?;
        surface.set_document_unit(SvgUnit::Pt);
        let cr = cairo::Context::new(&surface)?;
        cr.scale(crate::PT_PER_MM, crate::PT_PER_MM);
        let result = draw(&cr)?;
        drop(cr);
        let stream = surface.finish_output_stream().map_err(io::Error::from)?;
        surface.status()?;
        stream.downcast::<Fragment>().map_err(|_| anyhow!("unexpected SVG fragment stream"))?.finish()?;
        self.parts += 1;
        Ok(result)
    }

    pub(crate) fn finish(self) -> Result<()> {
        let mut output = self.output.borrow_mut();
        output.write_all(b"</svg>\n")?;
        output.flush()?;
        Ok(())
    }
}

struct Fragment {
    output: SvgOutput,
    first: bool,
    prefix: String,
    has_header: bool,
    buffer: Vec<u8>,
}

impl Fragment {
    fn new(output: SvgOutput, index: usize) -> Self {
        Self {
            output,
            first: index == 0,
            prefix: format!("part{index}-"),
            has_header: false,
            buffer: Vec::new(),
        }
    }

    fn forward(&mut self, limit: usize) -> io::Result<()> {
        let mut output = self.output.borrow_mut();
        let mut written = 0;
        if !self.first {
            // Cairo uses local IDs for clips, glyphs, and images. Its identifier attributes
            // and references use these forms, including `xlink:href` in SVG 1.1.
            for index in 0..limit {
                if index < written {
                    continue;
                }
                let rest = &self.buffer[index..];
                let marker = match rest[0] {
                    b' ' => b" id=\"".as_slice(),
                    b'u' => b"url(#",
                    b'h' => b"href=\"#",
                    _ => continue,
                };
                if rest.starts_with(marker) {
                    let end = index + marker.len();
                    output.write_all(&self.buffer[written..end])?;
                    output.write_all(self.prefix.as_bytes())?;
                    written = end;
                }
            }
        }
        let end = limit.max(written);
        output.write_all(&self.buffer[written..end])?;
        self.buffer.drain(..end);
        Ok(())
    }

    fn finish(mut self) -> io::Result<()> {
        let length = self
            .buffer
            .trim_ascii_end()
            .strip_suffix(b"</svg>")
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "SVG fragment is missing its closing tag")
            })?
            .len();
        self.buffer.truncate(length);
        self.forward(length)
    }
}

impl Write for Fragment {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        const TAIL: usize = 16;
        for bytes in bytes.chunks(16 * 1024) {
            self.buffer.extend_from_slice(bytes);
            if !self.has_header {
                let header = self.buffer.windows(4).position(|s| s == b"<svg").and_then(|start| {
                    self.buffer[start..].iter().position(|&b| b == b'>').map(|end| start + end + 1)
                });
                let Some(header) = header else { continue };
                if self.first {
                    self.output.borrow_mut().write_all(&self.buffer[..header])?;
                }
                self.buffer.drain(..header);
                self.has_header = true;
            }
            self.forward(self.buffer.len().saturating_sub(TAIL))?;
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.output.borrow_mut().flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combines_fragments_with_independent_clip_and_glyph_ids() {
        let file = std::env::temp_dir().join(format!("solvor-svg-fragments-{}.svg", std::process::id()));
        let output = Rc::new(RefCell::new(BufWriter::new(File::create(&file).unwrap())));
        let fragment = concat!(
            "<?xml version=\"1.0\"?>\n<svg>\n<defs>\n",
            "<clipPath id=\"clip-0\"/>\n<path id=\"glyph-0\"/>\n</defs>\n",
            "<g clip-path=\"url(#clip-0)\"><use xlink:href=\"#glyph-0\"/></g>\n</svg>\n"
        );
        for index in 0..2 {
            let mut writer = Fragment::new(output.clone(), index);
            for bytes in fragment.as_bytes().chunks(3) {
                writer.write_all(bytes).unwrap();
            }
            writer.finish().unwrap();
        }
        output.borrow_mut().write_all(b"</svg>\n").unwrap();
        output.borrow_mut().flush().unwrap();
        drop(output);
        let svg = std::fs::read_to_string(&file).unwrap();
        std::fs::remove_file(file).unwrap();
        assert_eq!(svg.matches("<svg>").count(), 1);
        assert_eq!(svg.matches("</svg>").count(), 1);
        assert!(svg.contains("id=\"clip-0\""));
        assert!(svg.contains("id=\"part1-clip-0\""));
        assert!(svg.contains("clip-path=\"url(#part1-clip-0)\""));
        assert!(svg.contains("id=\"part1-glyph-0\""));
        assert!(svg.contains("xlink:href=\"#part1-glyph-0\""));
    }
}
