# Capability-runtime threat model, 2026-10-07

This G-072/M2-S1 model maps capability-runtime threats to current controls, accepted future contracts and explicit trust boundaries before attenuation is implemented. It is a research delivery record, not a new language decision or a declaration that G-072 holds.

## Scope and evidence

Authority means permission to access or cause an effect. A capability is an unforgeable value representing authority; an effect is the compiler's nominal summary of authority code may exercise. An attacker here controls guest source, callable composition, ordinary input data, or the particular external actor identified in each scenario. The attacker does not already control the host kernel, compiler binary or trusted embedder.

Protected assets are root grant integrity, target confinement, resource ownership, private data and secrets, process/peer identity, and honest reporting of where enforcement stops. The model covers conventional open/restricted hosts, trusted embedding, and future native/component/package boundaries. It does not qualify an operating system or audit release infrastructure.

Evidence labels follow [the formal evidence vocabulary](../design/formal.md). “Tested” names existing executable assertions or the companion suite, not a proof. “Specified” means an accepted contract whose implementation remains unavailable. “Assumed” identifies a deployment trust obligation. No scenario is presented as a newly validated vulnerability.

[ADR-0149](../decisions/0149-a-row-starts-on-its-design-and-holds-on-its-evidence.md) permits this stage to start from accepted designs. G-047 and G-051 remain hold dependencies: the full row cannot be declared held before them. G-070 depends on G-072; future G-070 fixtures below are specification contracts, never a new start dependency back to G-070.

## Components and authority flow

| Boundary | Actual or designed control | Evidence and limit |
| --- | --- | --- |
| Source to capture summary | Nominal authority, forwarded callable summaries, unknown/top | [ADR-0080](../decisions/0080-uses-projects-nominal-captures.md); current forwarding tests in `crates/wizc/tests/effects.rs:262` and `crates/wizc/tests/effects.rs:305`. Stored explicit rows remain G-047 work. |
| Checked entry to launch | Allowance filters inferred need; canonical root contains exactly that need | `crates/wizc/src/authority.rs:329`, `:355`, `:364`; [ADR-0123](../decisions/0123-a-root-grant-is-what-was-checked-and-permitted.md). |
| Launch to guest | Ordinary opaque Caps; entry arguments transport the grant | `crates/wizc/src/interp/mod.rs:313`; `crates/wizc/tests/capabilities.rs:127`. Possession is carried today; capability-taking primitives are unbuilt. |
| Checked program to execution units | Assembly/source/AST identity and diagnostic validation | `crates/wizc/src/interp/mod.rs:133`; VM invokes it at `crates/wizc/src/vm/mod.rs:98`. |
| Guest to external effects | Current ambient primitives cross RuntimeDriver | `crates/wizc/src/runtime.rs:88`; [authority design](../design/authority.md) identifies absent attenuation. A driver is trusted host code, not an OS sandbox. |
| Task/resource lifetime | Structural cleanup across success and abnormal exits | [resource specification](../spec/12-resources.md); `crates/wizc/tests/resources.rs:601` exercises shielded suspending cancellation. Transfer remains unbuilt. |
| Native/component boundary | Native trust versus isolated explicit component imports | [ADR-0128](../decisions/0128-there-are-two-foreign-boundaries.md); G-077 to G-079 remain future. Native JIT execution of checked Wizzy is not a foreign C-ABI binding. |

The trusted embedder must authorize and execute the same checked program. `Launch` stores only a RootGrant (`crates/wizc/src/authority.rs:315`); it is not a program-bound authorization token. Checked/unit validation does not repair a host that deliberately supplies the wrong launch or a driver with broader semantics.

[ADR-0129](../decisions/0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md) specifies that open mode grants checked need within OS permissions without prompting and audit mode observes rather than restricts. Open launch admission exists today; audit mode remains unbuilt. Scoped flags are rejected today (`crates/wizc/src/authority.rs:255`). Whole-effect launch filtering is not an external-child sandbox.

## Threat dispositions

Each row's concrete experiment and cleanup contract is defined under the same identifier in [the adversarial fixture catalogue](capability-runtime-adversarial-fixtures-2026-10-07.md).

| ID | Threat and attacker | Protected property | Current disposition | Enforcer and evidence | Implementation owner |
| --- | --- | --- | --- | --- | --- |
| C01 | Root forgery and grant inflation. Guest source supplies constructor, pattern, comparison or broader launch flags. | Root authority equals checked need; no guest constructor reveals or mints Caps. | prevention | compiler opacity and launch preflight; `tested` | G-070 |
| C02 | Confused deputy. A guest callback invokes io through two forwarding functions. | A callback cannot erase the authority its caller reaches. | prevention | capture inference and Launch::authorize; `tested` | G-047 |
| C03 | Over-delegation. An untrusted recipient retains a broader capability than its operation needs. | Delegation never widens the original target or rights. | unsupported | future attenuation and delegation checker/primitive; `specified` | G-070 |
| C04 | Callable exercise and retained capture. Guest stores an authority-using callable behind a weaker type or captures authority without immediately exercising it. | Invocation authority and authority retained by capture remain separately visible. | unsupported | G-047 stored-row checker and future manifests; `specified` | G-047 |
| C05 | Local callable laundering. Guest retains a local io closure then invokes it. | Local binding does not erase inferred authority. | prevention | current capture inference and preflight; `tested` | G-047 |
| C06 | Authority serialization. Guest submits a capability or captured callable to a serializer or portable artifact. | Serialized data cannot mint executable authority. | unsupported | future serialization/type boundary; current portable-entry refusal; `specified` | G-047 / G-073 |
| C07 | Revocation and stale aliases. Recipient retains aliases, callbacks and an in-flight request after revocation. | Revocation cannot be bypassed by an older alias or a completed lookup. | unsupported | future revocation resource and primitive admission; `specified` | G-070 |
| C08 | Task authority smuggling. Guest installs Caps or captured authority into an identity-owned store. | Copyability alone never authorizes capability delegation across tasks. | prevention | current Data bounds; future explicit delegation; `tested` | G-051 / G-092 |
| C09 | Atomic transfer and cleanup. Sender/receiver cancellation, close, panic or abandonment races with handoff. | Exactly one owner holds a moved obligation, discharged once. | unsupported | G-051/G-092 independent ownership-transition corpus; `specified` | G-051 / G-092 |
| C10 | Path traversal and symlink race. A repository/path writer changes components, links or roots while a recipient opens a file. | Granted root and final opened object govern access, not stale path text. | unsupported | future root-bound host filesystem primitives; `specified` | G-070 / G-080 / G-081 / G-082 |
| C11 | DNS rebinding and redirect. A hostile resolver/server changes the address behind an allowed hostname or redirects to another target. | Network authority is checked against the endpoint actually connected. | unsupported | future network capability and target-driver enforcement; `specified` | G-070 / G-081 / G-082 |
| C12 | External child authority. Guest spawns an executable that uses ambient OS permissions outside the parent's language grant. | Language effects never masquerade as an external-process sandbox. | explicit trust | host policy and future OS restriction mechanism; `assumed` | G-070 / G-071 / G-081 / G-082 |
| C13 | Process identity reuse. A stale recorded pid names a new unrelated process. | Observation never grants authority over a replacement subject. | unsupported | future qualified process-handle primitive; `specified` | G-070 / G-081 |
| C14 | Private file and secret lifetime. Local peer reads an overly permissive file, trace or freed secret storage. | Private creation is private from creation; secret renderings redact and storage zeroes. | unsupported | future host private creation and Secret runtime representation; `specified` | G-070 / G-081 / G-134 |
| C15 | Private peer impersonation. An unrelated local client connects to a privileged private endpoint. | Channel possession/authentication identifies the intended peer without trusting claimed text. | unsupported | future private-channel host mechanism and secret authentication; `specified` | G-070 / G-081 / G-082 / G-134 |
| C16 | Component import escalation. Untrusted component requests filesystem/network imports not handed at instantiation. | Component authority is exactly its imports; traps remain contained. | unsupported | future Component Model instantiation/canonical ABI; `specified` | G-078 / G-079 |
| C17 | Native escape and callback retention. Foreign code exceeds its contract, keeps a borrow/callback, blocks or crashes. | Checked wrapper never claims memory isolation or crash containment for native code. | explicit trust | generated binding contract and evidence reporting; `specified` | G-077 / G-079 |
| C18 | Cleanup authority and cancellation. Task failure interrupts a close that suspends or leaves resources live. | Structural cleanup is shielded and discharges each live obligation once. | prevention | current shared unwind protocol; `tested` | G-051 / G-092 |
| C19 | Checked unit substitution. Trusted embedder accidentally supplies execution units from another checked source. | Execution consumes the units the checker approved. | prevention | interp::validate_execution and VM entry validation; `tested` | G-070 |
| C20 | Unchanged authority malicious update/build deputy. Dependency has unchanged effects but changed artifact, or build code requests undeclared inputs. | Authority diffs are not provenance and builds do not inherit open-mode trust. | unsupported | future package identity/policy and sealed build sandbox; `specified` | G-073 / G-074 / G-075 / G-076 |

“Unsupported” means the contract cannot currently be exercised as a capability-runtime guarantee. It does not imply the ambient API denies the attack. For C06, portable-root-entry refusal is current tested prevention, while general serialization refusal awaits its implementing rows. C08's tested Data restriction prevents current channel smuggling; it does not implement explicit delegation or resource Transfer.

## Trust and failure limits

Filesystem confinement must bind the granted root and opened object, including replacement, symlinks and host case rules. Existing compiler-service source confinement is a different consumer and cannot qualify a future filesystem capability. DNS names similarly cannot stand in for the actual admitted endpoint. These target-driver obligations come from the [consumer requirements](consumer-foundation-handoff-2026-09-05.md), especially root-bound files, process identity and private peer contracts.

For native code, the checked wrapper's contract is evidence about the wrapper. Memory isolation, simulation adequacy and crash containment stop at the foreign call. Component enforcement requires a real component boundary and handed imports, not merely Wasm compilation. External children inherit host authority unless a separately qualified OS restriction enforces less.

[ADR-0139](../decisions/0139-secrets-are-minted-under-their-own-effect.md) separates replayable random from secret minting, requires redaction and zeroing, and treats recorded secret replies as private material. Digest vectors establish functional byte agreement only; they establish neither secure entropy nor fixed-time execution. Private peer identity requires an actual host credential/authentication mechanism.

Revocation needs a declared primitive-admission linearization and an explicit policy for already admitted operations. This model specifies the observations required to qualify that policy; it invents no revocation API or rollback guarantee.

## Impact calibration

A forged grant, outside-root read/write, wrong-process termination or impersonated privileged peer could add high-impact authority when its stated host/deployment prerequisite is present. A native compromise can affect the whole host process and remains explicit trust; a catastrophic native outcome is not evidence that the language promised isolation there.

A rejected launch, rejected Data crossing or contained component trap grants no new authority. An authorized open-mode child using existing OS permissions is expected behavior. Unchanged effect sets do not establish harmless updates. Scenarios remain hypotheses/contracts until their real enforcing boundary and host are exercised; no severity label substitutes for those prerequisites.

## Delivery and qualification

The companion suite uses real compiler, launch, walker and VM paths; it contains no substitute capability runtime, ignored future tests or second ownership model. The catalogue records exactly which controls are executable now and which require future row implementations. G-051/G-092 own the single independent four-state ownership model and exhaustive transfer timing corpus.

The model received a focused source review of entry validation, grant storage, driver effects and cleanup, followed by author-independent review. The review findings were resolved and the current controls passed source-bound checks before integration. This evidence is not an independent security audit.
