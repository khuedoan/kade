import AppIntents
import Foundation

typealias ShortcutCompletion = @convention(block) (AnyObject?, NSString?) -> Void
typealias ShortcutHandler = @convention(block) (
    UInt32, AnyObject?, NSDictionary?, ShortcutCompletion
) -> Void

@MainActor
@objc(KadeShortcutRuntime)
final class ShortcutRuntime: NSObject {
    private static var handler: ShortcutHandler?

    @objc(install:)
    static func install(_ handler: @escaping ShortcutHandler) {
        self.handler = handler
    }

    enum Operation: String {
        case sessions = "Sess"
        case currentSession = "CurS"
        case showSession = "Show"
        case newSession = "NewS"
        case machines = "Mach"
        case actions = "Acts"
        case performAction = "Perf"
        case runCommand = "RunC"
        case openFolders = "OpFd"

        var code: UInt32 {
            rawValue.utf8.reduce(0) { $0 << 8 | UInt32($1) }
        }
    }

    enum Reply: Sendable {
        case done
        case item([String: String])
        case list([[String: String]])
    }

    static func run(
        _ operation: Operation, direct: AnyObject? = nil, arguments: [String: AnyObject] = [:]
    ) async throws -> Reply {
        guard let handler else { throw ShortcutError("Open Kade and try again.") }

        return try await withCheckedThrowingContinuation { continuation in
            handler(operation.code, direct, arguments as NSDictionary) { result, error in
                if let error {
                    continuation.resume(throwing: ShortcutError(error as String))
                } else if let rows = result as? [[String: String]] {
                    continuation.resume(returning: .list(rows))
                } else if let row = result as? [String: String] {
                    continuation.resume(returning: .item(row))
                } else if result == nil {
                    continuation.resume(returning: .done)
                } else {
                    continuation.resume(throwing: ShortcutError("Kade returned an invalid result."))
                }
            }
        }
    }
}

struct ShortcutError: LocalizedError {
    let message: String

    init(_ message: String) {
        self.message = message
    }

    var errorDescription: String? { message }
}

struct KadeSession: AppEntity {
    static let typeDisplayRepresentation: TypeDisplayRepresentation = "Kade Session"
    static let defaultQuery = KadeSessionQuery()

    let session: String
    let name: String
    let machine: String
    let machineName: String

    var id: String { "\(session)@\(machine)" }
    var displayRepresentation: DisplayRepresentation {
        DisplayRepresentation(title: "\(name)", subtitle: "\(machineName)")
    }

    init(_ record: [String: String]) throws {
        guard let session = record["identifier"], let name = record["name"],
              let machine = record["machine"], let machineName = record["machineName"] else {
            throw ShortcutError("Kade did not return a session.")
        }
        self.session = session
        self.name = name
        self.machine = machine
        self.machineName = machineName
    }

    @MainActor
    static func list(onlyCurrent: Bool = false) async throws -> [KadeSession] {
        let value = try await ShortcutRuntime.run(onlyCurrent ? .currentSession : .sessions)
        guard case .list(let records) = value else {
            throw ShortcutError("Kade did not return the session list.")
        }
        return try records.map(KadeSession.init)
    }
}

struct KadeSessionQuery: EntityStringQuery {
    func entities(for identifiers: [String]) async throws -> [KadeSession] {
        let live = try await KadeSession.list()
        return identifiers.compactMap { id in live.first { $0.id == id } }
    }

    func entities(matching string: String) async throws -> [KadeSession] {
        try await KadeSession.list().filter { $0.name.localizedCaseInsensitiveContains(string) }
    }

    func suggestedEntities() async throws -> [KadeSession] {
        try await KadeSession.list()
    }
}

struct GetKadeSessions: AppIntent {
    static let title: LocalizedStringResource = "Get Kade Sessions"
    static let openAppWhenRun = true
    static let authenticationPolicy: IntentAuthenticationPolicy = .requiresLocalDeviceAuthentication

    @Parameter(title: "Only Current Session", default: false)
    var onlyCurrent: Bool

    @MainActor
    func perform() async throws -> some IntentResult & ReturnsValue<[KadeSession]> {
        .result(value: try await KadeSession.list(onlyCurrent: onlyCurrent))
    }
}

struct OpenKadeSession: AppIntent {
    static let title: LocalizedStringResource = "Open Kade Session"
    static let openAppWhenRun = true
    static let authenticationPolicy: IntentAuthenticationPolicy = .requiresLocalDeviceAuthentication

    @Parameter(title: "Session")
    var session: KadeSession

    @MainActor
    func perform() async throws -> some IntentResult {
        _ = try await ShortcutRuntime.run(
            .showSession, direct: session.session as NSString,
            arguments: ["machine": session.machine as NSString]
        )
        return .result()
    }
}

struct NewKadeSession: AppIntent {
    static let title: LocalizedStringResource = "New Kade Session"
    static let openAppWhenRun = true
    static let authenticationPolicy: IntentAuthenticationPolicy = .requiresLocalDeviceAuthentication

    @Parameter(title: "Name")
    var name: String?

    @Parameter(title: "Machine", optionsProvider: KadeMachineOptions())
    var machine: String?

    @Parameter(title: "Folder", supportedTypeIdentifiers: ["public.folder"])
    var folder: IntentFile?

    @Parameter(title: "Command")
    var command: String?

    @MainActor
    func perform() async throws -> some IntentResult & ReturnsValue<KadeSession> {
        var arguments: [String: AnyObject] = [:]
        arguments["sessionName"] = name as NSString?
        arguments["machine"] = machine as NSString?
        arguments["folder"] = try folder.map(folderURL) as NSURL?
        arguments["command"] = command as NSString?
        let value = try await ShortcutRuntime.run(.newSession, arguments: arguments)
        return .result(value: try sessionResult(value))
    }
}

struct RunKadeAction: AppIntent {
    static let title: LocalizedStringResource = "Run Kade Action"
    static let openAppWhenRun = true
    static let authenticationPolicy: IntentAuthenticationPolicy = .requiresLocalDeviceAuthentication

    @Parameter(title: "Action", optionsProvider: KadeActionOptions())
    var action: String

    @MainActor
    func perform() async throws -> some IntentResult {
        _ = try await ShortcutRuntime.run(.performAction, direct: action as NSString)
        return .result()
    }
}

struct RunKadeCommand: AppIntent {
    static let title: LocalizedStringResource = "Run Command in Kade"
    static let openAppWhenRun = true
    static let authenticationPolicy: IntentAuthenticationPolicy = .requiresLocalDeviceAuthentication

    @Parameter(title: "Command")
    var command: String

    @Parameter(title: "Folder", supportedTypeIdentifiers: ["public.folder"])
    var folder: IntentFile?

    @Parameter(title: "Session")
    var session: KadeSession?

    @MainActor
    func perform() async throws -> some IntentResult & ReturnsValue<KadeSession> {
        var arguments: [String: AnyObject] = [:]
        arguments["session"] = session?.session as NSString?
        arguments["machine"] = session?.machine as NSString?
        arguments["folder"] = try folder.map(folderURL) as NSURL?
        let value = try await ShortcutRuntime.run(
            .runCommand, direct: command as NSString, arguments: arguments
        )
        return .result(value: try sessionResult(value))
    }
}

struct OpenFoldersInKade: AppIntent {
    static let title: LocalizedStringResource = "Open Folders in Kade"
    static let openAppWhenRun = true
    static let authenticationPolicy: IntentAuthenticationPolicy = .requiresLocalDeviceAuthentication

    @Parameter(title: "Folders", supportedTypeIdentifiers: ["public.folder"])
    var folders: [IntentFile]

    @MainActor
    func perform() async throws -> some IntentResult {
        _ = try await ShortcutRuntime.run(.openFolders, direct: try folders.map(folderURL) as NSArray)
        return .result()
    }
}

struct KadeActionOptions: DynamicOptionsProvider {
    @MainActor
    func results() async throws -> IntentItemCollection<String> {
        try await options(.actions)
    }
}

struct KadeMachineOptions: DynamicOptionsProvider {
    @MainActor
    func results() async throws -> IntentItemCollection<String> {
        try await options(.machines)
    }
}

@MainActor
private func options(_ operation: ShortcutRuntime.Operation) async throws -> IntentItemCollection<String> {
    let value = try await ShortcutRuntime.run(operation)
    guard case .list(let records) = value else {
        throw ShortcutError("Kade did not return the available choices.")
    }
    let items: [IntentItem<String>] = records.compactMap { record in
        guard let id = record["identifier"], let name = record["name"] else { return nil }
        return IntentItem(id, title: "\(name)")
    }
    return IntentItemCollection(sections: [IntentItemSection(items: items)])
}

private func folderURL(_ file: IntentFile) throws -> URL {
    guard let url = file.fileURL else { throw ShortcutError("Select a local folder.") }
    return url
}

private func sessionResult(_ value: ShortcutRuntime.Reply) throws -> KadeSession {
    guard case .item(let record) = value else {
        throw ShortcutError("Kade did not return a session.")
    }
    return try KadeSession(record)
}
