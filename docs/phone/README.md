# Phone to laptop pairing

Use memnoth on your laptop from a phone on the same Wi-Fi. The laptop does all
the work and keeps all the data. The phone only needs a browser.

**Status, 25 December 2026:** both parts are built and in review. Neither is
merged yet.

| Part | What it adds | Pull request | State |
| --- | --- | --- | --- |
| 1. Read | Scan a QR code, list chats, search memory, see a belief's history | [#87](https://github.com/Astrivya/memnoth/pull/87) | Open, CI passing |
| 2. Send | Read full chats, send a message, see the reply | [#91](https://github.com/Astrivya/memnoth/pull/91) | Open, CI passing, builds on #87 |
| 3. Approve | Approve or deny the agent's actions from the phone | None | Not started |

## Try it

Connect both devices to the same Wi-Fi and turn off any VPN. On the laptop:

```bash
mn serve --phone                   # read only
mn serve --phone --allow-prompts   # also send messages
```

Scan the QR code with the phone's camera. Sending messages needs a model
provider on the laptop (`mn connect add`) and uses its credits. Press `Ctrl+C`
on the laptop to stop.

## How it fits together

```mermaid
flowchart LR
    subgraph Phone
        B["Browser page"]
    end
    subgraph Laptop
        S["mn serve"]
        V[("Memory vault")]
        G[("Code graph")]
        C[("Saved chats")]
    end
    M["Model provider"]

    B <-->|"HTTP over Wi-Fi, with a token"| S
    S --> V
    S --> G
    S <--> C
    S <-->|"only with --allow-prompts"| M
```

The phone never talks to the model provider and never receives its API key.

## Pairing

```mermaid
sequenceDiagram
    actor You
    participant L as Laptop (mn serve)
    participant P as Phone browser

    You->>L: mn serve --phone
    L->>L: Find the Wi-Fi address, make a new token
    L-->>You: Show the QR code
    You->>P: Scan it
    P->>L: Open the page (no token sent)
    L-->>P: Page with no private data in it
    P->>P: Keep the token for this tab, remove it from the address bar
    P->>L: Ask for chats, with the token
    alt Token is correct
        L-->>P: Chats
    else Token is wrong or from an earlier run
        L-->>P: 401, page asks for a new scan
    end
```

The token sits after the `#` in the link. Browsers don't send that part to the
server, so the page's own script reads it and adds it to each data request.

## Sending a message

```mermaid
flowchart TD
    A["Send a message from the phone"] --> B{"Started with<br/>--allow-prompts?"}
    B -->|No| X["No send box, and the route does not exist"]
    B -->|Yes| C{"Already answering<br/>another message?"}
    C -->|Yes| Y["Refused, try again later"]
    C -->|No| D{"Which chat?"}
    D -->|New chat| E["Start phone-N"]
    D -->|A phone chat| F["Continue it"]
    D -->|A laptop chat| H["Copy it to a new phone-N"]
    E --> R["Laptop asks the model"]
    F --> R
    H --> R
    R --> Q{"Got an answer?"}
    Q -->|Yes| S["Save the question and answer, show them"]
    Q -->|No| Z["Show the error, save nothing"]
```

- **The page checks for the answer every second.** A long answer could outlast
  a single phone request, so the laptop works in the background.
- **Laptop chats are copied, not changed.** A chat open on the laptop is held in
  memory and saved as a whole file, which would overwrite the phone's message.

## Safety

| Risk | What happens today |
| --- | --- |
| Someone else on the Wi-Fi opens the page | They see an empty page. All data needs the token. |
| An old link or QR code | It stops working when the server restarts, because each `--phone` run makes a new token. |
| The model changing the laptop | It gets read-only memory and code graph tools. It can't edit files, run commands or read raw files such as `.env`. |
| Unwanted model spending | Sending is off unless `--allow-prompts` is given, and one message runs at a time. |
| Hidden content in chats | Tool and system messages are counted but not sent to the phone. |

Known limits:

- **Traffic is not encrypted.** Someone able to watch the Wi-Fi traffic could
  read chats and copy the token. Use a network you trust.
- **The token opens chats from every project**, not only the current folder.
- **Anyone with the token can use the owner's model** while `--allow-prompts`
  is on.
- **A phone chat open on the laptop at the same time** can still lose a message.

## What has been tested

- [x] Automated tests for the token, reading chats, sending, copying a laptop
      chat, one message at a time, and failed messages
- [x] CI on both pull requests
- [x] The page at phone size in a desktop browser, with a fake model
- [ ] A real phone on real Wi-Fi
- [ ] A real model provider

## Follow-ups

```mermaid
flowchart TD
    A["Part 1: read<br/>#87, in review"] --> B["Part 2: send<br/>#91, in review"]
    A --> T["Test on a real phone"]
    B --> T
    B --> D{"Team decisions"}
    D --> E["Encrypt the connection"]
    D --> F["Limit chats to one project"]
    D --> G["Part 3: approve actions"]
    E --> G

    classDef review fill:#fff3cd,stroke:#b58900,color:#222
    classDef todo fill:#eeeeee,stroke:#777777,color:#222
    class A,B review
    class T,D,E,F,G todo
```

1. **Test on a real phone** with a real model, for both parts.
2. **Merge #87, then #91.** #91 contains #87's commit.
3. **Encrypt the connection.** This should come before part 3, because a copied
   token could then approve real changes on the laptop.
4. **Part 3: approve or deny actions from the phone.** This would let the model
   do more than read, with a person agreeing to each step.
5. **Smaller improvements:** show the answer as it is written, and add a stop
   button.

### Questions for the team

- Is it fine for the phone to show chats from every project?
- Is trusted Wi-Fi enough for now, or is encryption needed before release?
- Should risky actions always need approval on the laptop, even after part 3?

## Where the code is

| File | What it holds |
| --- | --- |
| `src/integrations/serve.rs` | The server, the phone page, pairing and sending |
| `src/agent/ask.rs` | `answer_served`: runs a phone message with the limited tools |
| `src/cli.rs` | The `--phone` and `--allow-prompts` options |
| `tests/mcp/serve_auth.rs` | End-to-end tests against the real program |
