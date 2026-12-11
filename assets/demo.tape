# Renders assets/demo.gif. Needs decoy, curl and jq on PATH and free
# ports 7411-7413 and 5300.
# vhs assets/demo.tape
Output assets/demo.gif
Set Shell bash
Set FontSize 14
Set Width 1560
Set Height 420
Set Padding 24
Set TypingSpeed 30ms
Set Theme "Catppuccin Mocha"

Hide
Type "export DECOY_STATE_DIR=$(mktemp -d) PS1='$ ' && set -m && clear"
Enter
Show

Type "decoy serve --intercept api.stripe.com 2>/dev/null &"
Enter
Sleep 1500ms
Type "decoy run -- curl -s -w 'HTTP %{http_code}\n' -o /dev/null https://api.stripe.com/v1/payment_intents"
Enter
Sleep 2s
Type `curl -s -X POST localhost:7411/rules -d '{"host":"api.stripe.com","method":"POST","path":{"prefix":"/v1/payment_intents"},"respond":{"status":402,"json":{"error":{"code":"card_declined"}}}}' | jq -c '{id,host}'`
Enter
Sleep 2s
Type "decoy run -- curl -s -w '\nHTTP %{http_code}\n' -X POST https://api.stripe.com/v1/payment_intents -d amount=1000"
Enter
Sleep 2s
Type "curl -s 'localhost:7411/calls?host=api.stripe.com' | jq -c '.calls[] | {method, outcome, status: .response.status}'"
Enter
Sleep 4s

Hide
Type "kill %1"
Enter
