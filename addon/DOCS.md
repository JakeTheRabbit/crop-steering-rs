# Crop Steering (Rust)

**This add-on starts in shadow. It decides and logs every shot, and switches nothing.** It stays that way until you turn
**shadow** off here and then take a room live on the dashboard.

It is a separate program from the Python add-on, with its own page in the sidebar, its own port (8421, inside Home
Assistant only) and its own database. Both can be installed and running at the same time.

## Install

1. In Home Assistant, open **Settings → Apps** and its app store. Older versions call them **Add-ons**.
2. Open the menu at the top right, choose **Repositories**, add
   `https://github.com/JakeTheRabbit/crop-steering-rs` and close the window.
3. Find **Crop Steering (Rust)** in the store. If it is not there, choose **Check for updates** in the same menu and reload
   the page.
4. Press **Install**. The program is built from source on your machine, from the main branch of the repository. That can
   take half an hour or more on a small box and needs several GB of free disk space. Home Assistant shows nothing until it
   is done.
5. Leave **shadow** on under **Configuration**, and press **Start**.
6. Open **Crop Steering (Rust)** in the sidebar. The log's first line names the exact commit that runs, and says
   `shadow: true`.

If the build stops with "is not version ...", the repository moved on after Home Assistant last looked. Choose **Check for
updates** in the store and install again.

### Try a branch that is not on main yet

1. Copy this `addon` folder to the `/addons` share of the machine (with the Samba or SSH add-on), as
   `/addons/crop_steering_rs`.
2. In its `Dockerfile`, change `ARG SOURCE_REF=main` to the name of the branch.
3. In the store, choose **Check for updates**. It is listed with the local ones.

It has its own database, so it does not touch one installed from the repository.

## Options

- **shadow** (on): decide and log every shot, but switch nothing, whatever a room is set to. Leave it on while another
  controller waters the rooms.
- **log_level**: how much goes to the log.

## Beside the Python controller

1. Start the add-on with **shadow** on.
2. On the **Settings** page, use **Import a Room from the Python Controller**. It only reads Home Assistant. Walk the room
   with the list it shows: each zone's valve, moisture and EC sensors, and flow. It does not save a room with something
   missing unless you ask for that, and then the room stays switched off.
   Under **MISSING HERE** it names what the Python system has in use for the room and this one does not do. You are asked
   to accept that before the room goes live.
   Dosing pumps are not imported: add them on the **Dosing** page. A pump that is not set up says what is missing.
3. Switch the room's watering on here. In shadow that waters nothing. It lets the controller log the shots it would have
   fired.
4. Compare the two for at least a week with the room's **Compare** button. Look first at how many hours had data from both.
5. To hand a room over: switch the Python controller off for that room, turn **shadow** off here, restart the add-on,
   then press **Go live** on the room. It asks for the room's name, and refuses while the Python controller's switch
   reads on, for this room or for any room on the same pump.

A room goes live only on a day whose lights-on this controller has seen, so leave it in shadow for one morning at least.
It then goes on with today's phase, water and shots as the Python controller counted them, and does not start the day again.

If rooms share a pump and one of them stays on the Python controller, read
[Rooms on one pump](https://github.com/JakeTheRabbit/crop-steering-rs#rooms-on-one-pump) first.

Stopping the add-on closes any valve it has open before it exits, the CO2 valve too.
