// Uploads a file as mobile apps on Laravel do: it asks the backend for a temporary URL, sends the
// file straight to it and then tells the backend. It keeps the last upload in its preferences and
// in the keychain, to check that each test starts without them. Another tab has a list longer than
// the screen.
import Security
import SwiftUI

let api = "http://localhost:9898"

@main struct Fixture: App {
  var body: some Scene {
    WindowGroup {
      TabView {
        UploadScreen().tabItem { Text("New") }
        InvoicesScreen().tabItem { Text("Invoices") }
      }
    }
  }
}

struct InvoicesScreen: View {
  @State private var invoices = Array(1...40)

  var body: some View {
    ScrollView {
      ForEach(invoices, id: \.self) { number in
        HStack {
          Text("INV-\(number)")
          Text("\(number),50\u{a0}€")
          Button("Delete") { invoices.removeAll { $0 == number } }
        }
        .frame(height: 60)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("invoice-\(number)")
      }
    }
  }
}

struct Upload: Decodable {
  let url: URL
  let path: String
}

struct UploadScreen: View {
  @State private var name = ""
  @State private var status = "Ready"
  @State private var last = UserDefaults.standard.string(forKey: "last") ?? "none"
  @State private var secret = Keychain.read() ?? "none"

  var body: some View {
    VStack(spacing: 20) {
      TextField("File name", text: $name)
        .textInputAutocapitalization(.never)
        .autocorrectionDisabled()
        .textFieldStyle(.roundedBorder)
        .accessibilityIdentifier("name")
      Button("Upload invoice") { Task { await upload() } }
        .disabled(name.isEmpty)
        .accessibilityIdentifier("upload")
      Text(status).accessibilityIdentifier("status")
      Text("Last: \(last)").accessibilityIdentifier("last")
      Text("Secret: \(secret)").accessibilityIdentifier("secret")
    }.padding()
  }

  func upload() async {
    status = "Uploading"
    do {
      let upload = try JSONDecoder().decode(
        Upload.self, from: await send("POST", URL(string: "\(api)/api/uploads")!, ["name": name]))
      _ = try await send("PUT", upload.url, Data("invoice \(name)".utf8), "application/pdf")
      let answer = try await send(
        "POST", URL(string: "\(api)/api/invoices")!, ["path": upload.path])
      UserDefaults.standard.set(name, forKey: "last")
      Keychain.write(name)
      status = String(decoding: answer, as: UTF8.self)
    } catch {
      status = "Failed: \(error.localizedDescription)"
    }
  }

  func send(_ method: String, _ url: URL, _ body: [String: String]) async throws -> Data {
    try await send(method, url, JSONEncoder().encode(body), "application/json")
  }

  func send(_ method: String, _ url: URL, _ body: Data, _ type: String) async throws -> Data {
    var request = URLRequest(url: url)
    request.httpMethod = method
    request.setValue(type, forHTTPHeaderField: "Content-Type")
    request.setValue("application/json", forHTTPHeaderField: "Accept")
    let (data, response) = try await URLSession.shared.upload(for: request, from: body)
    let code = (response as! HTTPURLResponse).statusCode
    guard (200..<300).contains(code) else {
      throw NSError(
        domain: "HTTP", code: code,
        userInfo: [NSLocalizedDescriptionKey: "\(method) \(url.path) answered \(code)"])
    }
    return data
  }
}

enum Keychain {
  static let item: [CFString: Any] = [
    kSecClass: kSecClassGenericPassword, kSecAttrService: "fixture", kSecAttrAccount: "last",
  ]

  static func read() -> String? {
    var found: CFTypeRef?
    let query = item.merging([kSecReturnData: true]) { _, new in new }
    guard SecItemCopyMatching(query as CFDictionary, &found) == errSecSuccess else { return nil }
    return (found as? Data).map { String(decoding: $0, as: UTF8.self) }
  }

  static func write(_ value: String) {
    SecItemDelete(item as CFDictionary)
    let entry = item.merging([kSecValueData: Data(value.utf8)]) { _, new in new }
    SecItemAdd(entry as CFDictionary, nil)
  }
}
