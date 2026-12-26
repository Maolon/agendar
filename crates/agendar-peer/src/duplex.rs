use std::collections::VecDeque;
use std::io::{Error, ErrorKind, Read, Result, Write};
use std::net::TcpStream;
use std::ops::{Deref, DerefMut};
use std::time::{Duration, Instant};

use rustls::{ConnectionCommon, SideData, StreamOwned};

use crate::MAX_FRAME_BYTES;

const MAX_HELD_BYTES: usize = 3 * MAX_FRAME_BYTES;
const STALLED_PAUSE: Duration = Duration::from_millis(2);

pub(crate) struct Duplex<'a, C, S>
where
    C: DerefMut + Deref<Target = ConnectionCommon<S>>,
    S: SideData,
{
    tls: &'a mut StreamOwned<C, TcpStream>,
    held: VecDeque<u8>,
}

impl<'a, C, S> Duplex<'a, C, S>
where
    C: DerefMut + Deref<Target = ConnectionCommon<S>>,
    S: SideData,
{
    pub(crate) fn new(tls: &'a mut StreamOwned<C, TcpStream>) -> Self {
        Self {
            tls,
            held: VecDeque::new(),
        }
    }

    pub(crate) fn sock(&self) -> &TcpStream {
        &self.tls.sock
    }

    fn send_buffered(&mut self) -> Result<()> {
        if !self.tls.conn.wants_write() {
            return Ok(());
        }
        let limit = self.tls.sock.write_timeout()?;
        self.tls.sock.set_nonblocking(true)?;
        let sent = self.send_while_receiving(limit);
        self.tls.sock.set_nonblocking(false)?;
        sent
    }

    fn send_while_receiving(&mut self, limit: Option<Duration>) -> Result<()> {
        let mut progress = Instant::now();
        while self.tls.conn.wants_write() {
            match self.tls.conn.write_tls(&mut self.tls.sock) {
                Ok(0) => return Err(ErrorKind::WriteZero.into()),
                Ok(_) => progress = Instant::now(),
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    if self.receive()? {
                        progress = Instant::now();
                    } else if limit.is_some_and(|limit| progress.elapsed() >= limit) {
                        return Err(Error::new(ErrorKind::TimedOut, "peer stopped reading"));
                    } else {
                        std::thread::sleep(STALLED_PAUSE);
                    }
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    fn receive(&mut self) -> Result<bool> {
        self.hold_plaintext()?;
        if self.held.len() >= MAX_HELD_BYTES {
            return Ok(false);
        }
        match self.tls.conn.read_tls(&mut self.tls.sock) {
            Ok(0) => Err(ErrorKind::UnexpectedEof.into()),
            Ok(_) => {
                self.hold_plaintext()?;
                Ok(true)
            }
            Err(error)
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) =>
            {
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    fn hold_plaintext(&mut self) -> Result<()> {
        let state = self
            .tls
            .conn
            .process_new_packets()
            .map_err(|error| Error::new(ErrorKind::InvalidData, error))?;
        let mut plaintext = vec![0; state.plaintext_bytes_to_read()];
        self.tls.conn.reader().read_exact(&mut plaintext)?;
        self.held.extend(plaintext);
        Ok(())
    }
}

impl<C, S> Read for Duplex<'_, C, S>
where
    C: DerefMut + Deref<Target = ConnectionCommon<S>>,
    S: SideData,
{
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize> {
        if self.held.is_empty() {
            self.tls.read(buffer)
        } else {
            self.held.read(buffer)
        }
    }
}

impl<C, S> Write for Duplex<'_, C, S>
where
    C: DerefMut + Deref<Target = ConnectionCommon<S>>,
    S: SideData,
{
    fn write(&mut self, buffer: &[u8]) -> Result<usize> {
        self.send_buffered()?;
        let taken = self.tls.conn.writer().write(buffer)?;
        self.send_buffered()?;
        Ok(taken)
    }

    fn flush(&mut self) -> Result<()> {
        self.tls.conn.writer().flush()?;
        self.send_buffered()
    }
}
