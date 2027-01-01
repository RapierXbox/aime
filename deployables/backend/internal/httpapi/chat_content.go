package httpapi

import (
	"bytes"
	"encoding/json"
	"fmt"
	"regexp"
	"slices"
	"strings"

	"github.com/rapierxbox/aime/backend/internal/llm"
)

const maxTools = 64

var toolName = regexp.MustCompile(`^[a-zA-Z0-9_-]{1,64}$`)

// chatTool and chatBlock are the same as in llm, with the names a client uses
type chatTool struct {
	Name        string          `json:"name"`
	Description string          `json:"description"`
	InputSchema json.RawMessage `json:"input_schema"`
}

type chatBlock struct {
	Type      string          `json:"type"` // text | thinking | redacted_thinking | tool_call | tool_result
	Text      string          `json:"text"`
	Signature string          `json:"signature"`
	Data      string          `json:"data"`
	ID        string          `json:"id"`
	Name      string          `json:"name"`
	Input     json.RawMessage `json:"input"`
	Content   string          `json:"content"`
	IsError   bool            `json:"is_error"`
}

// chatContent is a plain text or, if blocks is not nil, a list of blocks. it looks the same in the json
type chatContent struct {
	text   string
	blocks []llm.Block
}

func (c *chatContent) UnmarshalJSON(raw []byte) error {
	if raw[0] != '[' {
		return json.Unmarshal(raw, &c.text)
	}
	var blocks []chatBlock
	dec := json.NewDecoder(bytes.NewReader(raw))
	dec.DisallowUnknownFields() // the outer decoder does not look in here
	if err := dec.Decode(&blocks); err != nil {
		return err
	}
	c.blocks = make([]llm.Block, len(blocks))
	for i, b := range blocks {
		c.blocks[i] = llm.Block(b)
	}
	return nil
}

func (c chatContent) MarshalJSON() ([]byte, error) {
	if c.blocks == nil {
		return json.Marshal(c.text)
	}
	blocks := make([]map[string]any, len(c.blocks))
	for i, b := range c.blocks {
		blocks[i] = blockJSON(b)
	}
	return json.Marshal(blocks)
}

// blockJSON is a block of an answer with exactly the fields of its type, also the empty ones
func blockJSON(b llm.Block) map[string]any {
	switch b.Type {
	case llm.BlockThinking:
		return map[string]any{"type": b.Type, "text": b.Text, "signature": b.Signature}
	case llm.BlockRedactedThinking:
		return map[string]any{"type": b.Type, "data": b.Data}
	case llm.BlockToolCall:
		return map[string]any{"type": b.Type, "id": b.ID, "name": b.Name, "input": b.Input}
	default:
		return map[string]any{"type": b.Type, "text": b.Text}
	}
}

// usesBlocks: a request with nothing but plain texts gets nothing but text back, as before there were tools
func (b chatReq) usesBlocks() bool {
	return len(b.Tools) > 0 || slices.ContainsFunc(b.Messages, func(m chatMessage) bool { return m.Content.blocks != nil })
}

func toolsToLLM(tools []chatTool, m *llm.Model) ([]llm.Tool, string) {
	if len(tools) > 0 && m.NoTools {
		return nil, "this model cannot use tools"
	}
	if len(tools) > maxTools {
		return nil, fmt.Sprintf("more than %d tools", maxTools)
	}
	var out []llm.Tool
	names := map[string]bool{}
	for _, t := range tools {
		switch {
		case !toolName.MatchString(t.Name):
			return nil, "the name of a tool must be 1..64 letters, digits, _ or -"
		case names[t.Name]:
			return nil, "two tools have the same name"
		case !llm.IsObject(t.InputSchema):
			return nil, "the input_schema of a tool must be a json object"
		}
		names[t.Name] = true
		out = append(out, llm.Tool(t))
	}
	return out, ""
}

func (m chatMessage) toLLM() (llm.Message, string) {
	out := llm.Message{Role: m.Role}
	if m.Content.blocks == nil {
		if out.Text = m.Content.text; strings.TrimSpace(out.Text) == "" {
			return out, "a message is empty"
		}
		return out, ""
	}
	text := false
	for _, b := range m.Content.blocks {
		if problem := checkBlock(m.Role, b); problem != "" {
			return out, problem
		}
		switch b.Type {
		case llm.BlockText:
			if strings.TrimSpace(b.Text) == "" {
				continue // models write them between calls, but do not take them back
			}
			text = true
		case llm.BlockToolResult:
			if text {
				return out, "tool results must come before the text"
			}
		}
		out.Blocks = append(out.Blocks, b)
	}
	if len(out.Blocks) == 0 {
		return out, "a message is empty"
	}
	return out, ""
}

func checkBlock(role string, b llm.Block) string {
	assistant := role == llm.RoleAssistant
	switch b.Type {
	case llm.BlockText:
		return ""
	case llm.BlockThinking, llm.BlockRedactedThinking, llm.BlockToolCall:
		if !assistant {
			return "thinking and tool calls are only for the assistant"
		}
	case llm.BlockToolResult:
		if assistant {
			return "tool results are only for the user"
		}
	default:
		return "unknown type of content"
	}
	switch {
	case b.Type == llm.BlockThinking && b.Signature == "", b.Type == llm.BlockRedactedThinking && b.Data == "":
		return "thinking must be sent back as it was received"
	case b.Type == llm.BlockToolCall && (b.ID == "" || b.Name == "" || !llm.IsObject(b.Input)):
		return "a tool call needs an id, a name and a json object as input"
	}
	return ""
}

// answerCalls checks that the results in a message belong to exactly the calls that wait for one, and returns
// the ids of the calls in this message
func answerCalls(waiting map[string]bool, blocks []llm.Block) (calls map[string]bool, problem string) {
	calls = map[string]bool{}
	for _, b := range blocks {
		switch b.Type {
		case llm.BlockToolCall:
			if calls[b.ID] {
				return nil, "two tool calls have the same id"
			}
			calls[b.ID] = true
		case llm.BlockToolResult:
			if !waiting[b.ID] {
				return nil, "a tool result has no call in the message before"
			}
			delete(waiting, b.ID)
		}
	}
	if len(waiting) > 0 {
		return nil, "every tool call needs a result in the next message"
	}
	return calls, ""
}
