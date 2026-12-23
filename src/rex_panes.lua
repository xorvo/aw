-- One CLI round trip per refresh. Never return a partial listing to GC.
local rows = {}
local function anchor(node)
  return node.block_id or (node.split and node.split.split_id) or ""
end

local function inspect(session)
  local sid = session.session_id
  local view = assert(rex.call("session.attach", {session_id=sid})).view
  for index, window in ipairs(view.windows or {}) do
    for _, layer in ipairs(window.layers) do
      local root = layer.layout or {}
      local other = false
      for _, block in ipairs(layer.blocks) do
        if block.creator_name ~= "com.superlogical.terminal" then other = true end
      end
      for _, block in ipairs(layer.blocks) do
        if block.creator_name == "com.superlogical.terminal" then
          local function read(method)
            local ok, value = pcall(rex.call, "block.method", {
              session_id=sid, block_id=block.block_id, method=method
            })
            if ok and value then return value end
            return {}
          end
          local row = { id=block.block_id, session=view.label, sid=sid, window=window.window_id,
            index=index, active=window.window_id==view.active_window_id,
            focused=block.block_id==window.focused_block_id,
            tab=window.label or "", label=block.label or "", title="", cwd="", command="" }
          if layer.kind == "tiled" then
            row.other = other
            row.root = anchor(root)
            if root.split then row.right = anchor(root.split.after) end
          end
          if (view.label:sub(1,3) == "aw-" or view.label:sub(1,9) == "AW Shelf ") and row.label ~= "aw-workspaces"
              and row.label ~= "aw-activity" and row.label ~= "aw-sidebar" and row.label ~= "aw-popup" then
            local fg = read("process").foreground or {}
            row.pid = fg.pid or 0
            row.cwd, row.command = fg.cwd or "", fg.name or ""
            local title = read("title")
            if not title.owner or title.owner.pid == fg.pid then row.title = title.title or "" end
            local status
            for _, record in ipairs(read("program_status").records or {}) do
              if record.owner and record.owner.pid == fg.pid then status = record; break end
              if not record.owner and not status then status = record end
            end
            if status then
              row.agent_title = status.title
              row.state, row.updated, row.progress = status.state, status.updated_at, status.progress
              row.app = status.effective_app or status.app
              row.message = status.msg
            end
          end
          table.insert(rows, row)
        end
      end
    end
  end
end
for _, session in ipairs(rex.call("session.list").sessions or {}) do
  if not rex.args.managed or rex.args.managed[session.session_id] == session.label then
    inspect(session)
  end
end
return {count=#rows, panes=rows}
