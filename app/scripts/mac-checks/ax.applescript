-- Reads and drives a running app through System Events, for the scripts of app/scripts/mac-checks.
-- Usage: osascript ax.applescript <command> [argument]
-- The process is the one whose bundle identifier is in the environment variable AX_BUNDLE (Rckeep by default).
-- Commands:
--   windows         how many windows the process shows
--   dump            one line per element of the front window: role, name, title, description, value, placeholder, x y w h
--   press <label>   presses the first button-like element carrying that label
--   rect <label>    prints "x y w h" of the first element carrying that label
--   find <text>     prints the dump line of every element of the front window that has that text anywhere
--   row <name>      prints "x y w h", the role and the text of the widest element, at most 40 high, whose text starts with that name
--   window          prints "x y w h" of the front window
--   dumpall         every window of the process with its whole tree
--   windowlist      the elements directly under the process and every process that has windows, which tells where a dialog lives
--   presslast <label>  presses the last button-like element of the front window carrying that label
--   pressall <label>   presses the first button-like element of any window carrying that label
--   type <text>     types the text into whatever has the focus
--   key <name>      presses tab, return or escape
--   chord <keys>    presses a key with modifiers, written like cmd+v or cmd+shift+g
--   front           brings the process to the front
--   close           presses the close button of the front window
--   green           prints "subrole enabled" of the zoom and full-screen buttons of the front window
--   tray            prints "x y w h" of the first menu bar item the process owns
--   trayinfo        prints that item as one dump line, its title included
--   trayitems       prints the entries of the menu that item shows
--   trayclick <label>  presses an entry of that menu
-- Errors that mean "the thing is not there" carry the words "ax: not found"; macOS's own refusals carry its codes.

on run argv
	set verb to item 1 of argv
	set wanted to ""
	if (count of argv) > 1 then set wanted to item 2 of argv
	set bundleId to system attribute "AX_BUNDLE"
	if bundleId is "" then set bundleId to "com.rckeep.desktop"

	tell application "System Events"
		try
			set proc to first application process whose bundle identifier is bundleId
		on error
			error "ax: not found: process" number 4000
		end try
		if verb is "windows" then return (count of windows of proc) as text
		if verb is "type" then
			set frontmost of proc to true
			keystroke wanted
			return ""
		end if
		if verb is "key" then
			set frontmost of proc to true
			if wanted is "tab" then key code 48
			if wanted is "return" then key code 36
			if wanted is "escape" then key code 53
			return ""
		end if
		if verb is "chord" then
			set frontmost of proc to true
			my chord(wanted)
			return ""
		end if
		if verb is "front" then
			set frontmost of proc to true
			return ""
		end if
		if verb is "windowlist" then
			set rows_ to {}
			try
				repeat with e in (every UI element of proc)
					set end of rows_ to "element" & tab & my describeElement(contents of e)
				end repeat
			on error m
				set end of rows_ to "error" & tab & m
			end try
			try
				repeat with pRef in (every application process whose background only is false)
					set p to contents of pRef
					set names_ to ""
					try
						repeat with wRef in (every window of p)
							set names_ to names_ & (my textOf(name of (contents of wRef))) & " | "
						end repeat
					end try
					set end of rows_ to "process" & tab & (my textOf(name of p)) & tab & (my textOf(bundle identifier of p)) & tab & names_
				end repeat
			on error m
				set end of rows_ to "error" & tab & m
			end try
			return my joined(rows_)
		end if
		if verb is "dumpall" or verb is "pressall" then
			set rows_ to {}
			set count_ to count of windows of proc
			repeat with i from 1 to count_
				try
					set theWindow to window i of proc
					if my visitElement(theWindow, verb, wanted, rows_) then return ""
					set windowElements to entire contents of theWindow
					repeat with elementRef in windowElements
						if my visitElement(contents of elementRef, verb, wanted, rows_) then return ""
					end repeat
				on error m
					set end of rows_ to "AXError" & tab & m
				end try
			end repeat
			if verb is "dumpall" then return my joined(rows_)
			error "ax: not found: " & wanted number 4000
		end if
		if verb starts with "tray" then
			try
				set trayItem to menu bar item 1 of menu bar 2 of proc
			on error
				error "ax: not found: menu bar item" number 4000
			end try
			if verb is "tray" then return my rectOf(trayItem)
			if verb is "trayinfo" then return my describeElement(trayItem)
			if verb is "trayclick" then
				click (first menu item of menu 1 of trayItem whose name is wanted)
				return ""
			end if
			return my joined(name of every menu item of menu 1 of trayItem)
		end if
		if (count of windows of proc) is 0 then error "ax: not found: window" number 4000
		set win to window 1 of proc
		if verb is "window" then return my rectOf(win)
		if verb is "close" then
			click (first button of win whose subrole is "AXCloseButton")
			return ""
		end if
		if verb is "green" then
			set found to {}
			repeat with b in (every button of win)
				set sr to ""
				try
					set sr to my textOf(subrole of b)
				end try
				if sr is "AXZoomButton" or sr is "AXFullScreenButton" then
					set end of found to sr & " " & ((enabled of b) as text)
				end if
			end repeat
			if (count of found) is 0 then error "ax: not found: green button" number 4000
			return my joined(found)
		end if

		set allElements to entire contents of win
		if verb is "presslast" then
			repeat with i from (count of allElements) to 1 by -1
				set e to item i of allElements
				if my carries(e, wanted) and my pressable(e) then
					perform action "AXPress" of e
					return ""
				end if
			end repeat
			error "ax: not found: " & wanted number 4000
		end if
		if verb is "find" then
			set rows_ to {}
			repeat with elementRef in allElements
				set e to contents of elementRef
				set line_ to my describeElement(e)
				if line_ contains wanted then set end of rows_ to line_
			end repeat
			return my joined(rows_)
		end if
		if verb is "row" then
			set bestLine to ""
			set bestArea to -1
			repeat with elementRef in allElements
				set e to contents of elementRef
				set parts to my fieldsOf(e)
				repeat with i from 2 to 6
					if my startsWithName(item i of parts, wanted) then
						set r to my rectOf(e)
						if r is not "" then
							set dims to words of r
							set area to ((item 3 of dims) as integer) * ((item 4 of dims) as integer)
							if ((item 4 of dims) as integer) <= 40 and area > bestArea then
								set bestArea to area
								set bestLine to r & tab & (item 1 of parts) & tab & my flatten(item i of parts)
							end if
						end if
						exit repeat
					end if
				end repeat
			end repeat
			if bestLine is not "" then return bestLine
			error "ax: not found: " & wanted number 4000
		end if
		if verb is "dump" then
			set rows_ to {}
			repeat with elementRef in allElements
				set end of rows_ to my describeElement(contents of elementRef)
			end repeat
			return my joined(rows_)
		end if
		repeat with elementRef in allElements
			set e to contents of elementRef
			if my carries(e, wanted) then
				if verb is "rect" then return my rectOf(e)
				if verb is "press" and my pressable(e) then
					perform action "AXPress" of e
					return ""
				end if
			end if
		end repeat
	end tell
	error "ax: not found: " & wanted number 4000
end run

-- Types a key with modifiers into the frontmost process; the spec is written like cmd+shift+g.
on chord(spec)
	set AppleScript's text item delimiters to "+"
	set parts to text items of spec
	set AppleScript's text item delimiters to ""
	set mods to {}
	tell application "System Events"
		repeat with i from 1 to (count of parts) - 1
			set m to item i of parts
			if m is "cmd" then set end of mods to command down
			if m is "shift" then set end of mods to shift down
			if m is "alt" then set end of mods to option down
			if m is "ctrl" then set end of mods to control down
		end repeat
		keystroke (last item of parts) using mods
	end tell
end chord

-- Whether the text starts with the name, which then ends or is followed by a space, a line break or a comma.
on startsWithName(t, nm)
	if t is "" or (count of t) < (count of nm) then return false
	if (text 1 thru (count of nm) of t) is not nm then return false
	if (count of t) is (count of nm) then return true
	return (character ((count of nm) + 1) of t) is in {" ", tab, return, linefeed, ","}
end startsWithName

-- For dumpall adds the element to the rows; for pressall presses it when it carries the label, and says whether it did.
on visitElement(e, verb, wanted, rows_)
	if verb is "pressall" then
		if my carries(e, wanted) and my pressable(e) then
			tell application "System Events" to perform action "AXPress" of e
			return true
		end if
	else
		set end of rows_ to my describeElement(e)
	end if
	return false
end visitElement

-- Text of a value that may be missing.
on textOf(v)
	try
		if v is missing value then return ""
		return v as text
	on error
		return ""
	end try
end textOf

-- The six fields of an element, as a list of text.
on fieldsOf(e)
	tell application "System Events"
		set role_ to ""
		set name_ to ""
		set title_ to ""
		set desc_ to ""
		set value_ to ""
		set hint_ to ""
		try
			set role_ to my textOf(role of e)
		end try
		try
			set name_ to my textOf(name of e)
		end try
		try
			set title_ to my textOf(title of e)
		end try
		try
			set desc_ to my textOf(accessibility description of e)
		end try
		try
			set value_ to my textOf(value of e)
		end try
		try
			set hint_ to my textOf(value of attribute "AXPlaceholderValue" of e)
		end try
	end tell
	return {role_, name_, title_, desc_, value_, hint_}
end fieldsOf

-- One tab-separated line for the dump, with tabs and line breaks inside the fields flattened.
on describeElement(e)
	set parts to my fieldsOf(e)
	set flat to {}
	repeat with p in parts
		set end of flat to my flatten(p as text)
	end repeat
	set end of flat to my rectOf(e)
	set AppleScript's text item delimiters to tab
	set line_ to flat as text
	set AppleScript's text item delimiters to ""
	return line_
end describeElement

-- Replaces tabs and line breaks with spaces.
on flatten(s)
	set joinedText to ""
	repeat with c in characters of s
		set ch to c as text
		if ch is in {tab, return, linefeed} then
			set joinedText to joinedText & " "
		else
			set joinedText to joinedText & ch
		end if
	end repeat
	return joinedText
end flatten

-- Whether any text field of the element is exactly the label.
on carries(e, wantedLabel)
	set parts to my fieldsOf(e)
	repeat with i from 2 to 6
		if (item i of parts) is wantedLabel then return true
	end repeat
	return false
end carries

-- Whether the element is something a person presses.
on pressable(e)
	set r to item 1 of my fieldsOf(e)
	return r is in {"AXButton", "AXCheckBox", "AXRadioButton", "AXMenuItem", "AXPopUpButton", "AXMenuButton"}
end pressable

-- "x y w h" of an element, or empty when it has no position.
on rectOf(e)
	tell application "System Events"
		try
			set p to position of e
			set s to size of e
			return ((item 1 of p) as text) & " " & ((item 2 of p) as text) & " " & ((item 1 of s) as text) & " " & ((item 2 of s) as text)
		on error
			return ""
		end try
	end tell
end rectOf

-- The items of a list, one per line.
on joined(items_)
	set AppleScript's text item delimiters to linefeed
	set joinedText to items_ as text
	set AppleScript's text item delimiters to ""
	return joinedText
end joined
