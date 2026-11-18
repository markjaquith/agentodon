// Standalone experiment, not part of the Agentodon executable.
// swiftc examples/retina-sidebar.swift -o /path/to/retina-sidebar
// Run inside a Rex terminal. Pass an Agentodon socket path to show one live card.
import AppKit
import CoreText
import ImageIO
import UniformTypeIdentifiers

let esc = "\u{1b}"
func send(_ text: String) {
    FileHandle.standardOutput.write(Data(text.utf8))
}
func kitty(_ args: String, _ payload: String = "") {
    send("\(esc)_G\(args);\(payload)\(esc)\\")
}

struct Card: Equatable {
    let title: String
    let detail: String
    let status: String
    var tint: UInt32 {
        switch status {
        case "Working": 0xf4cf86
        case "Blocked", "Error": 0xeda1ae
        case "Done", "Idle": 0x9ce2b3
        default: 0xb1b8cb
        }
    }
}

struct Grid: Equatable {
    let rows: Int
    let columns: Int
    let pixelHeight: Int
    let pixelWidth: Int

    var placement: (columns: Int, rows: Int, width: Int, height: Int)? {
        guard rows >= 9, columns >= 4, pixelWidth % columns == 0,
              pixelHeight % rows == 0 else { return nil }
        let cellWidth = pixelWidth / columns
        let cellHeight = pixelHeight / rows
        guard (1...256).contains(cellWidth), (1...256).contains(cellHeight) else { return nil }
        let maxColumnsByHeight = (rows - 7) * cellHeight * 264 / (130 * cellWidth)
        let c = min(columns - 1, maxColumnsByHeight, max(1, (594 + cellWidth / 2) / cellWidth))
        let width = c * cellWidth
        let r = (width * 130 + 264 * cellHeight - 1) / (264 * cellHeight)
        guard r + 7 <= rows, width >= 80 else { return nil }
        return (c, r, width, r * cellHeight)
    }
}

func png(_ card: Card, width: Int, height: Int) -> Data? {
    guard let context = CGContext(
        data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
        space: CGColorSpace(name: CGColorSpace.sRGB)!,
        bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue
    ) else { return nil }
    let scale = CGFloat(width) / 264
    context.translateBy(x: 0, y: CGFloat(height))
    context.scaleBy(x: scale, y: -scale)

    func ink(_ rgb: UInt32) -> NSColor {
        NSColor(srgbRed: CGFloat((rgb >> 16) & 255) / 255,
                green: CGFloat((rgb >> 8) & 255) / 255,
                blue: CGFloat(rgb & 255) / 255, alpha: 1)
    }
    func box(_ x: CGFloat, _ y: CGFloat, _ w: CGFloat, _ h: CGFloat, _ r: CGFloat, _ color: UInt32) {
        context.setFillColor(ink(color).cgColor)
        context.addPath(CGPath(roundedRect: CGRect(x: x, y: y, width: w, height: h),
                               cornerWidth: r, cornerHeight: r, transform: nil))
        context.fillPath()
    }
    func label(_ text: String, _ x: CGFloat, _ y: CGFloat, _ width: CGFloat,
               _ size: CGFloat, _ color: UInt32, _ weight: NSFont.Weight = .regular) {
        let attributes: [NSAttributedString.Key: Any] = [
            .font: NSFont.systemFont(ofSize: size, weight: weight), .foregroundColor: ink(color),
        ]
        let line = CTLineCreateWithAttributedString(NSAttributedString(string: text, attributes: attributes))
        let ellipsis = CTLineCreateWithAttributedString(NSAttributedString(string: "…", attributes: attributes))
        context.textMatrix = CGAffineTransform(scaleX: 1, y: -1)
        context.textPosition = CGPoint(x: x, y: y)
        CTLineDraw(CTLineCreateTruncatedLine(line, width, .end, ellipsis) ?? line, context)
    }
    box(0, 0, 264, CGFloat(height) / scale, 0, 0x1a1c25)
    label("Agents", 16, 29, 240, 20, 0xf1f2f5, .semibold)
    box(12, 43, 240, 1, 0, 0x343747)
    box(8, 52, 248, 64, 7, 0x30374b)
    box(8, 70, 2, 28, 1, 0x9db7ff)
    box(16, 71, 7, 7, 3.5, card.tint)
    label(card.title, 32, 79, 210, 14, 0xf1f2f5, .semibold)
    label(card.detail, 32, 100, 144, 11, 0xb1b8cb)
    label(card.status, 183, 100, 66, 11, card.tint, .medium)

    let data = NSMutableData()
    guard let image = context.makeImage(),
          let dest = CGImageDestinationCreateWithData(data, UTType.png.identifier as CFString, 1, nil)
    else { return nil }
    CGImageDestinationAddImage(dest, image, nil)
    return CGImageDestinationFinalize(dest) ? data as Data : nil
}

func subscribe(_ path: String) -> FileHandle? {
    var address = sockaddr_un()
    let bytes = Array(path.utf8CString)
    guard bytes.count <= MemoryLayout.size(ofValue: address.sun_path) else { return nil }
    address.sun_family = sa_family_t(AF_UNIX)
    address.sun_len = UInt8(MemoryLayout<sockaddr_un>.size)
    withUnsafeMutableBytes(of: &address.sun_path) { $0.copyBytes(from: bytes.map(UInt8.init(bitPattern:))) }
    let fd = socket(AF_UNIX, SOCK_STREAM, 0)
    guard fd >= 0 else { return nil }
    let length = socklen_t(address.sun_len)
    let result = withUnsafePointer(to: &address) {
        $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { connect(fd, $0, length) }
    }
    let request = Data("{\"command\":\"subscribe\"}\n".utf8)
    guard result == 0, request.withUnsafeBytes({ Darwin.send(fd, $0.baseAddress, $0.count, MSG_NOSIGNAL) })
        == request.count else {
        close(fd)
        return nil
    }
    return FileHandle(fileDescriptor: fd, closeOnDealloc: true)
}

func displayText(_ value: String) -> String {
    String(String.UnicodeScalarView(value.unicodeScalars.filter {
        !CharacterSet.controlCharacters.contains($0)
    }.prefix(200)))
}

func run() {
    var saved = termios()
    guard tcgetattr(STDIN_FILENO, &saved) == 0, isatty(STDOUT_FILENO) == 1 else { return }
    var raw = saved
    cfmakeraw(&raw)
    guard tcsetattr(STDIN_FILENO, TCSANOW, &raw) == 0 else { return }
    var imageID = 72
    send("\(esc)[?1049h\(esc)[?25l\(esc)[?7l")
    defer {
        kitty("a=d,d=I,i=\(imageID),q=2")
        send("\(esc)[?2048l\(esc)[?7h\(esc)[?25h\(esc)[?1049l")
        tcsetattr(STDIN_FILENO, TCSANOW, &saved)
    }

    let livePath = CommandLine.arguments.dropFirst().first
    let waiting = Card(title: "No agent yet", detail: "Waiting for a session snapshot", status: "")
    let session = ProcessInfo.processInfo.environment["REX_SESSION"]
    var card = livePath == nil
        ? Card(title: "Refine the sidebar", detail: "OpenCode · sample data", status: "Working")
        : waiting
    var subscription = livePath.flatMap(subscribe)
    if livePath != nil && subscription == nil {
        card = Card(title: "Agentodon unavailable", detail: "Could not open the snapshot socket", status: "")
    }
    var incoming = Data()
    var terminalInput = Data()
    var grid: Grid?
    var graphics = false
    var redraws = 0
    var confirmed = false
    func receiveTerminal(_ bytes: ArraySlice<UInt8>) {
        terminalInput.append(contentsOf: bytes)
        while let start = terminalInput.firstIndex(of: 27) {
            terminalInput.removeSubrange(..<start)
            let body = terminalInput.dropFirst()
            guard let kind = body.first else { return }
            if kind == 91 { // CSI: the first final byte ends the report.
                guard let end = body.dropFirst().firstIndex(where: { (64...126).contains($0) }) else { break }
                let fields = String(decoding: body.dropFirst().prefix(upTo: end), as: UTF8.self)
                    .split(separator: ";", omittingEmptySubsequences: false)
                let dimensions = fields.dropFirst().compactMap { Int($0) }
                if terminalInput[end] == 116, fields.first == "48", fields.count == 5,
                   dimensions.count == 4, dimensions.allSatisfy({ (1...65535).contains($0) }) {
                    grid = Grid(rows: dimensions[0], columns: dimensions[1],
                                pixelHeight: dimensions[2], pixelWidth: dimensions[3])
                }
                terminalInput.removeSubrange(...end)
            } else if kind == 95 { // APC: Kitty replies end with ESC backslash.
                guard let end = terminalInput.range(of: Data([27, 92]), in: body.startIndex..<body.endIndex)
                else { break }
                let reply = String(decoding: body.dropFirst().prefix(upTo: end.lowerBound), as: UTF8.self)
                if reply == "Gi=71;OK" { graphics = true }
                if reply.hasPrefix("Gi=\(imageID),") || reply.hasPrefix("Gi=\(imageID);") {
                    if reply.hasSuffix(";OK") { confirmed = true }
                    else { graphics = false }
                }
                terminalInput.removeSubrange(..<end.upperBound)
            } else {
                terminalInput.removeFirst()
            }
        }
        if terminalInput.first != 27 || terminalInput.count > 4096 { terminalInput.removeAll() }
    }

    func diagnostics() {
        guard graphics, let grid, let p = grid.placement else { return }
        send("\(esc)[\(p.rows + 4);1H\(esc)[2KDraw \(redraws) · \(grid.columns)×\(grid.rows)\r\n"
             + "\(esc)[2KPixels: \(p.width)×\(p.height)\r\n"
             + "\(esc)[2KCells: \(grid.pixelWidth / grid.columns)×\(grid.pixelHeight / grid.rows) px\r\n"
             + "\(esc)[2KKitty: \(confirmed ? "OK" : "waiting")\r\n")
    }

    func redraw() {
        redraws += 1
        confirmed = false
        kitty("a=d,d=I,i=\(imageID),q=2")
        imageID += 1
        send("\(esc)[2J\(esc)[1;1HAgentodon · Retina card experiment\r\n"
             + "Ctrl-C: exit\r\n\r\n")
        guard graphics, let grid, let p = grid.placement,
              let bytes = png(card, width: p.width, height: p.height) else {
            send("\(card.title)\r\n\(card.detail) \(card.status)\r\n\r\n"
                 + "Text fallback · waiting for usable graphics and geometry\r\n")
            return
        }
        let data = Array(bytes.base64EncodedData())
        for start in stride(from: 0, to: data.count, by: 4096) {
            let end = min(start + 4096, data.count)
            let params = start == 0 ? "a=T,t=d,f=100,i=\(imageID),p=1,c=\(p.columns),r=\(p.rows),C=1," : ""
            kitty("\(params)m=\(end == data.count ? 0 : 1)", String(decoding: data[start..<end], as: UTF8.self))
        }
        diagnostics()
    }

    redraw()
    kitty("a=q,t=d,f=24,s=1,v=1,i=71", "AAAA")
    send("\(esc)[?2048h") // Rex sends the current geometry immediately, then only on changes.
    while true {
        var fds = [
            pollfd(fd: STDIN_FILENO, events: Int16(POLLIN), revents: 0),
            pollfd(fd: subscription?.fileDescriptor ?? -1, events: Int16(POLLIN), revents: 0),
        ]
        if poll(&fds, nfds_t(fds.count), -1) < 0 {
            if errno == EINTR { continue }
            break
        }
        var buffer = [UInt8](repeating: 0, count: 4096)
        let oldGrid = grid
        let oldGraphics = graphics
        let oldCard = card
        let wasConfirmed = confirmed
        if fds[0].revents != 0 {
            let count = read(STDIN_FILENO, &buffer, buffer.count)
            if count <= 0 || buffer.prefix(count).contains(3) { break }
            receiveTerminal(buffer.prefix(count))
        }
        if fds[1].revents != 0, let sub = subscription {
            let count = read(sub.fileDescriptor, &buffer, buffer.count)
            if count <= 0 {
                subscription = nil
                card = Card(title: "Agentodon disconnected", detail: "Snapshot stream closed", status: "")
            } else {
                incoming.append(contentsOf: buffer.prefix(count))
                while let end = incoming.firstIndex(of: 10) {
                    if let root = (try? JSONSerialization.jsonObject(with: Data(incoming[..<end]))) as? [String: Any],
                       let agents = root["agents"] as? [[String: Any]] {
                        let selection = (root["session_selections"] as? [String: Any])?[session ?? ""]
                            ?? root["selected"]
                        let selected = selection as? String
                        let scoped = agents.filter { $0["session_id"] as? String == session }
                        if root["connected"] as? Bool != true {
                            card = Card(title: "Rex disconnected", detail: "Waiting for Agentodon", status: "")
                        } else if let agent = scoped.first(where: {
                            $0["block_id"] as? String == selected
                        }) ?? scoped.first {
                            let title = [agent["tab"], agent["pane"]].compactMap { $0 as? String }
                                .filter { !$0.isEmpty }.joined(separator: " · ")
                            card = Card(title: displayText(title),
                                        detail: displayText(agent["process"] as? String ?? ""),
                                        status: displayText(agent["state"] as? String ?? "").capitalized)
                        } else {
                            card = Card(title: "No agents", detail: "This Rex session", status: "")
                        }
                    }
                    incoming.removeSubrange(...end)
                }
                if incoming.count > 65536 { subscription = nil }
            }
        }
        if card != oldCard || grid != oldGrid || graphics != oldGraphics { redraw() }
        else if confirmed != wasConfirmed { diagnostics() }
    }
}

run()
