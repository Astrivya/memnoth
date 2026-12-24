type ReadHalf = tokio::net::tcp::OwnedReadHalf;
type WriteHalf = tokio::net::tcp::OwnedWriteHalf;
/// A duplex stream to a harness-API endpoint (TCP socket).
pub struct Stream {
    reader: BufReader<ReadHalf>,
    writer: WriteHalf,
}
impl Stream {
    /// Connect to a socket at `path` (interpreted as a TCP address on Windows).
    pub async fn connect(path: impl AsRef<Path>) -> Result<Self> {
        let addr = resolve_addr(path.as_ref())?;
        let stream = TcpStream::connect(addr)
            .await
            .map_err(|e| anyhow::anyhow!("connect {}: {}", addr, e))?;
        let (reader, writer) = stream.into_split();
        Ok(Stream {
            reader: BufReader::new(reader),
            writer,
        })
    }

    /// Split the stream into reader and writer halves.
    pub fn into_split(self) -> (BufReader<ReadHalf>, WriteHalf) {
        (self.reader, self.writer)
    }

    /// Get a mutable reference to the reader half.
    pub fn reader_mut(&mut self) -> &mut BufReader<ReadHalf> {
        &mut self.reader
    }

    /// Get a mutable reference to the writer half.
    pub fn writer_mut(&mut self) -> &mut WriteHalf {
        &mut self.writer
    }
}
impl AsyncRead for Stream {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let this = unsafe { self.map_unchecked_mut(|s| &mut s.reader) };
        this.poll_read(cx, buf)
    }
}
impl AsyncWrite for Stream {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        let this = unsafe { self.map_unchecked_mut(|s| &mut s.writer) };
        this.poll_write(cx, buf)
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let this = unsafe { self.map_unchecked_mut(|s| &mut s.writer) };
        this.poll_flush(cx)
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let this = unsafe { self.map_unchecked_mut(|s| &mut s.writer) };
        this.poll_shutdown(cx)
    }
}
/// A listener on a TCP socket.
pub struct Listener {
    inner: TcpListener,
}
impl Listener {
    /// Bind to a socket path (interpreted as a TCP address).
    pub async fn bind(path: impl AsRef<Path>) -> Result<Self> {
        let addr = resolve_addr(path.as_ref())?;
        let listener = TcpListener::bind(addr)
            .await
            .map_err(|e| anyhow::anyhow!("bind {}: {}", addr, e))?;
        Ok(Listener { inner: listener })
    }

    /// Accept an incoming connection.
    pub async fn accept(&self) -> Result<(Stream, SocketAddr)> {
        let (stream, peer) = self
            .inner
            .accept()
            .await
            .map_err(|e| anyhow::anyhow!("accept: {}", e))?;
        let (reader, writer) = stream.into_split();
        let stream = Stream {
            reader: BufReader::new(reader),
            writer,
        };
        Ok((stream, peer))
    }
}
