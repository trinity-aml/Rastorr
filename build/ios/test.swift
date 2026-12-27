// Uses TorrServerKit like an app does: test <port> <folder>

import Foundation
import TorrServerKit

func check(_ isGood: Bool, _ message: String) {
    if !isGood {
        print("FAILED: \(message)")
        exit(1)
    }
}

/// The answer of the server, without the system's rules for addresses that are not HTTPS.
func get(_ path: String, _ port: Int) -> String {
    let connection = socket(AF_INET, SOCK_STREAM, 0)
    defer { close(connection) }
    var address = sockaddr_in()
    address.sin_family = sa_family_t(AF_INET)
    address.sin_port = in_port_t(port).bigEndian
    address.sin_addr.s_addr = inet_addr("127.0.0.1")
    let size = socklen_t(MemoryLayout<sockaddr_in>.size)
    let result = withUnsafePointer(to: &address) {
        $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { connect(connection, $0, size) }
    }
    if result != 0 {
        return "no connection"
    }
    let request = Array("GET \(path) HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n".utf8)
    _ = send(connection, request, request.count, 0)
    var (answer, part) = (Data(), [UInt8](repeating: 0, count: 65536))
    while case let count = recv(connection, &part, part.count, 0), count > 0 {
        answer.append(contentsOf: part[..<count])
    }
    return String(decoding: answer, as: UTF8.self)
}

let port = Int(CommandLine.arguments[1])!
let folder = CommandLine.arguments[2]

for round in 1...2 {
    check(!TorrserverkitIsRunning(), "it runs before the start")
    let error = TorrserverkitStartServer(port, folder)
    check(error.isEmpty, error)
    check(TorrserverkitIsRunning(), "it does not run after start \(round)")
    check(TorrserverkitStartServer(port, folder) == "server is already running", "it starts twice")
    let version = get("/echo", port).components(separatedBy: "\r\n").last!
    check(version.hasPrefix("MatriX."), "/echo says \(version)")
    check(get("/", port).contains("<title>TorrServer-RS"), "there is no web interface")
    print("start \(round): \(version)")
    // time for the requests to other servers, see test.sh
    sleep(round == 1 ? 10 : 1)
    let stopError = TorrserverkitStopServer()
    check(stopError.isEmpty, stopError)
    check(get("/echo", port) == "no connection", "it answers after the end")
}
print("TorrServerKit works")
