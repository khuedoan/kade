import Std

set_option autoImplicit false

namespace Kade.Agent

inductive ClaudeMode where
  | plan | manual
  deriving DecidableEq

inductive Flag where
  | selector | model (value : String) | permission (mode : Option ClaudeMode) | prompt | unsupported
  deriving DecidableEq

structure Options where
  selected : Bool
  model : Option String
  permission : Option (Option ClaudeMode)
  deriving DecidableEq

def parse : List Flag → Option Options
  | [] => some ⟨false, none, none⟩
  | flag :: rest => match flag, parse rest with
    | .selector, some ⟨false, m, p⟩ => some ⟨true, m, p⟩
    | .model m, some ⟨s, none, p⟩ => some ⟨s, some m, p⟩
    | .permission p, some ⟨s, m, none⟩ => some ⟨s, m, some p⟩
    | .prompt, options => if flag ∈ rest then none else options
    | _, _ => none

def model : Flag → Option String
  | .model m => some m
  | _ => none

def permission : Flag → Option (Option ClaudeMode)
  | .permission p => some p
  | _ => none

theorem exactOptions (flags : List Flag) (opts : Options) (ok : parse flags = some opts) :
    .unsupported ∉ flags ∧
    flags.count .selector = (if opts.selected then 1 else 0) ∧
    flags.filterMap model = opts.model.toList ∧
    flags.filterMap permission = opts.permission.toList := by
  induction flags generalizing opts with
  | nil =>
    simp [parse] at ok
    subst opts
    simp
  | cons flag rest ih =>
    cases result : parse rest with
    | none => cases flag <;> simp [parse, result] at ok
    | some previous =>
      have safe := ih previous result
      by_cases duplicate : flag ∈ rest <;>
        rcases previous with ⟨_ | _, _ | value, _ | mode⟩ <;> cases flag <;>
        simp [parse, result, duplicate] at ok <;> subst opts <;>
        simp_all [List.filterMap_cons, model, permission]

def command (session : String) (opts : Options) : List String :=
  ["claude", "--resume", session] ++
    (opts.model.toList.flatMap fun value => ["--model", value]) ++
    match opts.permission.join with
    | none => []
    | some .plan => ["--permission-mode", "plan"]
    | some .manual => ["--permission-mode", "manual"]

theorem exactlyOneSession (session : String) (opts : Options) :
    (command session opts).take 3 = ["claude", "--resume", session] := by
  rfl

def session := "b36ef561-ac47-4be2-867a-c7086df02dcb"

def examples : List (List String × List Flag) := [
  ([], []),
  (["-c"], [.selector]),
  (["--resume", session], [.selector]),
  (["--resume=" ++ session], [.selector]),
  (["--model", "sonnet"], [.model "sonnet"]),
  (["--model=opus[1m]"], [.model "opus[1m]"]),
  (["--model"], [.unsupported]),
  (["--model=-c"], [.unsupported]),
  (["--model=$(bad)"], [.unsupported]),
  (["-r", "other"], [.unsupported]),
  (["--allowedTools", "Read", "Glob"], []),
  (["--settings", "local.json"], [.unsupported]),
  (["--append-system-prompt", "Use short answers"], [.unsupported]),
  (["--name", "Test session"], []),
  (["--permission-mode", "plan"], [.permission (some .plan)]),
  (["--permission-mode=manual"], [.permission (some .manual)]),
  (["--dangerously-skip-permissions"], [.permission none]),
  (["fix the bug"], [.prompt]),
  (["-p", "prompt"], [.unsupported])
]

def additionalClaude : List (List String × List Flag) := [
  (["fix it", "--add-dir", "../api", "../web"], [.prompt]),
  (["--add-dir", "../api", "../web", "--verbose"], []),
  (["--add-dir=../api", "fix it"], [.prompt]),
  (["--add-dir", "../api", "setup-token"], [.unsupported]),
  (["--add-dir", "../api", "../web", "--print"], [.unsupported]),
  (["--allowed-tools", "Read", "attach"], [.unsupported]),
  (["--permission-mode", "default"], [.unsupported]),
  (["--permission-mode", "acceptEdits"], [.unsupported]),
  (["--permission-mode", "dontAsk"], [.unsupported]),
  (["--permission-mode", "auto"], [.unsupported]),
  (["--permission-mode", "bypassPermissions"], [.permission none]),
  (["--allow-dangerously-skip-permissions", "--permission-mode", "plan"],
    [.permission (some .plan)]),
  (["--settings={}", "--permission-mode", "plan"], [.unsupported, .permission (some .plan)]),
  (["--mcp-config", "tools.json"], [.unsupported]),
  (["--strict-mcp-config", "--mcp-config", "tools.json"], [.unsupported]),
  (["--disallowedTools", "Edit"], [.unsupported]),
  (["--tools", ""], [.unsupported]),
  (["--effort", "high", "--name", "Review"], []),
  (["--sandbox"], [.unsupported]),
  (["--remote-control"], [.unsupported]),
  (["--verbose", "auto-mode"], [.unsupported])
]

inductive CodexFlag where
  | readOnly | untrusted | bypass | unsupported
  deriving DecidableEq

structure CodexOptions where
  readOnly : Bool
  untrusted : Bool
  bypass : Bool
  deriving DecidableEq

def parseCodex : List CodexFlag → Option CodexOptions
  | [] => some ⟨false, false, false⟩
  | flag :: rest => match flag, parseCodex rest with
    | .readOnly, some ⟨false, approval, false⟩ => some ⟨true, approval, false⟩
    | .untrusted, some ⟨sandbox, false, false⟩ => some ⟨sandbox, true, false⟩
    | .bypass, some ⟨false, false, false⟩ => some ⟨false, false, true⟩
    | _, _ => none

theorem exactCodexOptions (flags : List CodexFlag) (opts : CodexOptions)
    (ok : parseCodex flags = some opts) :
    .unsupported ∉ flags ∧ (.readOnly ∈ flags ↔ opts.readOnly = true) ∧
    (.untrusted ∈ flags ↔ opts.untrusted = true) := by
  induction flags generalizing opts with
  | nil => simp [parseCodex] at ok; subst opts; simp
  | cons flag rest ih =>
    cases result : parseCodex rest with
    | none => cases flag <;> simp [parseCodex, result] at ok
    | some previous =>
      have safe := ih previous result
      rcases previous with ⟨_ | _, _ | _, _ | _⟩ <;> cases flag <;>
        simp [parseCodex, result] at ok <;> subst opts <;> simp_all

def codexCommand (id : String) (opts : CodexOptions) : List String :=
  ["codex", "resume", id] ++
    (if opts.readOnly then ["--sandbox", "read-only"] else []) ++
    (if opts.untrusted then ["--ask-for-approval", "untrusted"] else [])

def codexExamples : List (List String × List CodexFlag) := [
  ([], []),
  (["-s", "read-only"], [.readOnly]),
  (["--sandbox=read-only"], [.readOnly]),
  (["-a", "untrusted"], [.untrusted]),
  (["--ask-for-approval=untrusted"], [.untrusted]),
  (["--yolo"], [.bypass]),
  (["--dangerously-bypass-approvals-and-sandbox"], [.bypass]),
  (["--full-auto"], [.unsupported]),
  (["--sandbox", "workspace-write"], [.unsupported]),
  (["--sandbox=danger-full-access"], [.unsupported]),
  (["--ask-for-approval=on-request"], [.unsupported]),
  (["--ask-for-approval", "on-failure"], [.unsupported]),
  (["-a", "never"], [.unsupported]),
  (["--config", "approval_policy=never"], [.unsupported]),
  (["exec"], [.unsupported]),
  (["--search"], [])
]

end Kade.Agent

open Kade.Agent in
def main : IO Unit := do
  for (left, before) in examples do
    for (right, after) in examples do
      if !left.isEmpty || right.isEmpty then
        let args := String.intercalate "|" ("claude" :: (left ++ right))
        let expected := match parse (before ++ after) with
          | some opts => String.intercalate "|" (command session opts)
          | none => "-"
        IO.println s!"{args}\t{expected}"
  for (args, flags) in additionalClaude do
    let expected := match parse flags with
      | some opts => String.intercalate "|" (command session opts)
      | none => "-"
    IO.println s!"{String.intercalate "|" ("claude" :: args)}\t{expected}"
  for (left, before) in codexExamples do
    for (right, after) in codexExamples do
      if !left.isEmpty || right.isEmpty then
        let args := String.intercalate "|" ("codex" :: (left ++ right))
        let expected := match parseCodex (before ++ after) with
          | some opts => String.intercalate "|" (codexCommand session opts)
          | none => "-"
        IO.println s!"{args}\t{expected}"
  IO.println s!"codex|resume|{session}|--sandbox|read-only\t{String.intercalate "|" (codexCommand session ⟨true, false, false⟩)}"
